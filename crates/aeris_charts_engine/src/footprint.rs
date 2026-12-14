//! Tick-truth aggregation for footprint / numbers-bar series.
//!
//! The retained trade tape is authoritative. Bars, price levels, delta extrema, POC, and
//! imbalances are derived state and can be rebuilt deterministically after a late event. Rendering
//! consumes [`FootprintBar`] values; it never attempts to infer order flow from OHLC rows.

use std::collections::HashMap;

use aeris_charts_core::model::data_layer::{SeriesId, SeriesIdError};
use aeris_charts_core::model::data_validation::{MAX_SAFE_VALUE, MIN_SAFE_VALUE};
use aeris_charts_core::style::{DEFAULT_NEGATIVE_RGB, DEFAULT_POSITIVE_RGB};
use aeris_charts_render::color::Color;

use crate::{ChartEngine, PriceFormatKind, SeriesEntry, SeriesKind, SeriesPriceFormat};

/// Default point-of-control yellow, shared by both themes. The platform palette has no yellow
/// token; the POC needs a hue distinct from the bid/ask pair and the warning orange so the
/// heaviest row reads at a glance in every cell mode.
pub const DEFAULT_POC_RGB: (u8, u8, u8) = (0xe8, 0xc5, 0x1a);

const MICROS_PER_SECOND: i64 = 1_000_000;
const REPLAY_CHECKPOINT_INTERVAL: usize = 1_024;
const MAX_REPLAY_CHECKPOINTS: usize = 64;
const MIN_TIMESTAMP_MICROS: i64 = -62_167_219_200 * MICROS_PER_SECOND;
const MAX_TIMESTAMP_MICROS: i64 = 253_402_300_799 * MICROS_PER_SECOND + 999_999;
pub const MAX_TRADE_STREAMS: usize = 64;
pub const MAX_TRADE_STREAM_KEY_BYTES: usize = 128;
pub const MAX_TIME_AND_SALES_ROWS: usize = 4_096;
/// Hard ceiling on the raw tape an order-flow presentation retains. Past it the oldest whole
/// bars are sealed with the shared retention hysteresis: their trades are released and the
/// finished bars stay as history, so completed footprints outlive any raw window.
pub const ORDER_FLOW_MAX_RETAINED_TRADES: usize = 262_144;
/// Trading sessions of sealed history an order-flow stream keeps. Older sessions are evicted.
pub const ORDER_FLOW_MAX_RETAINED_SESSIONS: usize = 5;
/// Memory ceiling of one order-flow stream: raw tape plus sealed history. The oldest sealed bars
/// are evicted with the shared retention hysteresis once it is exceeded.
pub const ORDER_FLOW_MAX_STREAM_BYTES: usize = 384 * 1024 * 1024;
/// Footprint bar spacing in CSS px that fits `bid x ask` numbers at the default font size.
pub const FOOTPRINT_BAR_SPACING: f64 = 104.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TradeStreamStats {
    pub revision: u64,
    pub stream_capacity_bytes: usize,
    pub dependent_count: usize,
    pub dependent_rebuilds: u64,
    pub dependent_incremental_updates: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct ReplaySeekStats {
    pub previous_clock_micros: Option<i64>,
    pub clock_micros: Option<i64>,
    pub visible_trades: usize,
    pub rebuilt_trades: usize,
    pub incremental_trades: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct ReplayClockStats {
    pub previous_clock_micros: Option<i64>,
    pub clock_micros: Option<i64>,
    pub stream_count: usize,
    pub visible_trades: usize,
    pub rebuilt_trades: usize,
    pub incremental_trades: usize,
}

/// Which side initiated a trade. Unknown trades remain in total volume but never manufacture bid
/// or ask volume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AggressorSide {
    Buy,
    Sell,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TimeAndSalesOptions {
    pub minimum_volume: f64,
    pub side: Option<AggressorSide>,
    pub max_rows: usize,
}

impl Default for TimeAndSalesOptions {
    fn default() -> Self {
        Self {
            minimum_volume: 0.0,
            side: None,
            max_rows: 500,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct TimeAndSalesRow {
    pub timestamp_micros: i64,
    pub price: f64,
    pub volume: f64,
    pub aggressor: AggressorSide,
    pub trade_id: Option<u64>,
    pub conditions: u32,
}

/// One raw trade event. `timestamp_micros` is signed Unix time at microsecond resolution. The
/// optional quote is the market state at the trade and is used only when `aggressor` is unknown.
#[derive(Clone, Debug, PartialEq)]
pub struct FootprintTrade {
    pub timestamp_micros: i64,
    pub price: f64,
    pub volume: f64,
    pub aggressor: AggressorSide,
    pub bid: Option<f64>,
    pub ask: Option<f64>,
    /// Feed ordering within an equal timestamp. Missing sequences retain input order.
    pub sequence: Option<u64>,
    /// Stable provider identity used for idempotent correction/replay when available.
    pub trade_id: Option<u64>,
    /// Opaque feed condition bits retained for later microstructure extensions.
    pub conditions: u32,
    /// Host-defined session identity. A change starts a new bar and resets session delta.
    pub session_id: Option<u64>,
}

/// The bar-building policy. Time bars are aligned to `anchor_micros`; trade and volume bars start
/// at their first event. A trade is never split between volume bars.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FootprintBarAggregation {
    Time {
        interval_micros: u64,
        anchor_micros: i64,
    },
    Trades {
        trades_per_bar: u32,
    },
    Volume {
        volume_per_bar: f64,
    },
    /// Close a bar once its high-low span reaches this many integer ticks. A trade is never
    /// split; the event that reaches the threshold remains in the closing bar.
    Range {
        range_ticks: u32,
    },
}

impl Default for FootprintBarAggregation {
    fn default() -> Self {
        Self::Time {
            interval_micros: 60_000_000,
            anchor_micros: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FootprintImbalanceOptions {
    /// Dominant volume divided by the diagonally adjacent opposite-side volume.
    pub ratio: f64,
    /// Minimum dominant-side volume required before a level can be imbalanced.
    pub minimum_volume: f64,
    /// Adjacent imbalanced levels required to mark the complete run as stacked.
    pub consecutive_levels: u32,
}

impl Default for FootprintImbalanceOptions {
    fn default() -> Self {
        Self {
            ratio: 3.0,
            minimum_volume: 10.0,
            consecutive_levels: 3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FootprintAggregationOptions {
    /// Instrument price increment. Every trade must lie on this grid.
    pub tick_size: f64,
    /// Ticks grouped into one footprint row. `1` keeps one row per tick; larger values
    /// aggregate adjacent ticks so dense instruments stay legible.
    pub ticks_per_row: u32,
    pub bars: FootprintBarAggregation,
    pub imbalance: FootprintImbalanceOptions,
}

impl FootprintAggregationOptions {
    /// Price height of one footprint row.
    #[must_use]
    pub fn row_size(&self) -> f64 {
        self.tick_size * f64::from(self.ticks_per_row)
    }

    /// Row identity containing `price`; the row spans `ticks_per_row` ticks starting at
    /// `row * row_size()`.
    pub(crate) fn row_level(&self, price: f64) -> i64 {
        price_level(price, self.tick_size).div_euclid(i64::from(self.ticks_per_row.max(1)))
    }
}

/// How each footprint row is painted. Every mode reads the same stored bar; none rebuilds the
/// tape or changes the stored bid/ask, delta, POC, or diagonal imbalance truth. Every mode draws a
/// thin OHLC candle beside its rows, on the left for single-column modes and centered between
/// the two columns of dual-column modes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FootprintCellMode {
    /// Left candle; one total-volume histogram per row tinted by row delta, POC filled.
    VolumeProfile,
    /// Centered candle; bid histogram and number on the left, ask on the right, POC edge badges.
    #[default]
    BidAskProfile,
    /// Left candle; one signed-delta histogram per row tinted by sign, POC badge on the right edge.
    DeltaProfile,
    /// Centered candle; delta histogram on the left, total-volume histogram on the right.
    DeltaVolumeSplit,
    /// Centered candle; full-width bid and ask boxes shaded by volume, POC edge badges.
    BidAskBox,
    /// Left candle; one full-width box per row tinted by net delta, POC filled.
    VolumeBox,
}

impl FootprintCellMode {
    /// Modes that print two values per row on either side of a centered candle.
    #[must_use]
    pub const fn is_dual_column(self) -> bool {
        matches!(
            self,
            Self::BidAskProfile | Self::DeltaVolumeSplit | Self::BidAskBox
        )
    }

    /// Modes whose rows are uniform full-width boxes rather than proportional histograms.
    #[must_use]
    pub const fn is_box(self) -> bool {
        matches!(self, Self::BidAskBox | Self::VolumeBox)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FootprintVisualOptions {
    pub cell_mode: FootprintCellMode,
    pub font_size: f64,
    /// Sell (bid) bars. The `--negative` default paints cell bars in the theme's order-book sell
    /// colour (`#ffacbf` in light); the cluster candle keeps `--negative`.
    pub bid_color: Color,
    pub ask_color: Color,
    pub positive_delta_color: Color,
    pub negative_delta_color: Color,
    /// `None` prints every number in the theme's `--text-primary` and retokenizes on theme changes.
    pub text_color: Option<Color>,
    /// Tile behind the printed numbers. `None` follows the theme (the raised tile tone in light,
    /// `--surface-secondary` in dark) and retokenizes on theme changes.
    pub cell_color: Option<Color>,
    /// Point of control: the filled row of the volume modes and the edge badges of the others.
    /// Defaults to [`DEFAULT_POC_RGB`] yellow in both themes.
    pub poc_color: Color,
    pub stacked_bid_color: Color,
    pub stacked_ask_color: Color,
    /// Print each bar's delta and total volume under its cluster.
    pub show_bar_summary: bool,
    /// Merge stored rows into display rows that stay legible at the current zoom.
    pub adaptive_rows: bool,
    /// Opacity of the row histograms and the peak box shade, 0-1.
    pub histogram_opacity: f64,
    /// Opacity of a single imbalance's bid/ask tint, 0-1. Stacked runs stay opaque.
    pub imbalance_opacity: f64,
    /// Cluster candle of a bar that closed at or above its open. `None` follows `ask_color`.
    pub range_up_color: Option<Color>,
    /// Cluster candle of a bar that closed below its open. `None` follows `bid_color`.
    pub range_down_color: Option<Color>,
    /// Volume line of the bar summary. `None` follows the cell text color.
    pub summary_text_color: Option<Color>,
    /// Rows of the volume modes whose volume carries no net delta. `None` follows the cell text
    /// color.
    pub unclassified_color: Option<Color>,
    /// Weight of plain cell numbers and the summary volume line, 100-900.
    pub text_weight: u16,
    /// Weight of imbalanced cell numbers and the summary delta line, 100-900.
    pub strong_text_weight: u16,
    /// `None` follows the chart layout font family.
    pub font_family: Option<String>,
    /// Point-of-control badge thickness: badges are 2 CSS px wider than this value (1-4).
    pub poc_width: f64,
    /// Mark the point-of-control row.
    pub show_poc: bool,
    /// Tint imbalanced cells and print them in the strong weight. Imbalance data is unaffected.
    pub show_imbalances: bool,
    /// Draw each cluster's thin OHLC candle; its space stays reserved when off.
    pub show_range_strip: bool,
    /// Extend untested completed bar POCs rightward as dashed lines until price revisits them.
    pub show_naked_pocs: bool,
    /// Extend stacked bid/ask imbalance runs rightward as translucent zones until price tests them.
    pub show_stacked_imbalance_zones: bool,
    /// Mark and extend unfinished auctions (non-zero bid at bar high or ask at bar low) until tested.
    pub show_unfinished_auctions: bool,
    /// Expand the per-bar summary footer from 2 lines (`Δ`, `V`) to 4 aligned lines (`Δ`, `Δ%`, `V`, `Σ`).
    pub show_extended_summary: bool,
}

impl Default for FootprintVisualOptions {
    fn default() -> Self {
        let buy = Color::rgb(
            DEFAULT_POSITIVE_RGB.0,
            DEFAULT_POSITIVE_RGB.1,
            DEFAULT_POSITIVE_RGB.2,
        );
        let sell = Color::rgb(
            DEFAULT_NEGATIVE_RGB.0,
            DEFAULT_NEGATIVE_RGB.1,
            DEFAULT_NEGATIVE_RGB.2,
        );
        Self {
            cell_mode: FootprintCellMode::BidAskProfile,
            font_size: 10.0,
            bid_color: sell,
            ask_color: buy,
            positive_delta_color: buy,
            negative_delta_color: sell,
            text_color: None,
            cell_color: None,
            poc_color: Color::rgb(DEFAULT_POC_RGB.0, DEFAULT_POC_RGB.1, DEFAULT_POC_RGB.2),
            stacked_bid_color: sell,
            stacked_ask_color: buy,
            show_bar_summary: true,
            adaptive_rows: false,
            histogram_opacity: f64::from(crate::frame::HISTOGRAM_ALPHA) / 255.0,
            imbalance_opacity: f64::from(crate::frame::SINGLE_IMBALANCE_ALPHA) / 255.0,
            range_up_color: None,
            range_down_color: None,
            summary_text_color: None,
            unclassified_color: None,
            text_weight: 500,
            strong_text_weight: 700,
            font_family: None,
            poc_width: 1.0,
            show_poc: true,
            show_imbalances: true,
            show_range_strip: true,
            show_naked_pocs: false,
            show_stacked_imbalance_zones: false,
            show_unfinished_auctions: false,
            show_extended_summary: false,
        }
    }
}

impl FootprintVisualOptions {
    pub(crate) fn reset_style_to_defaults(&mut self) {
        let defaults = Self::default();
        self.font_size = defaults.font_size;
        self.bid_color = defaults.bid_color;
        self.ask_color = defaults.ask_color;
        self.positive_delta_color = defaults.positive_delta_color;
        self.negative_delta_color = defaults.negative_delta_color;
        self.text_color = defaults.text_color;
        self.cell_color = defaults.cell_color;
        self.poc_color = defaults.poc_color;
        self.stacked_bid_color = defaults.stacked_bid_color;
        self.stacked_ask_color = defaults.stacked_ask_color;
        self.histogram_opacity = defaults.histogram_opacity;
        self.imbalance_opacity = defaults.imbalance_opacity;
        self.range_up_color = defaults.range_up_color;
        self.range_down_color = defaults.range_down_color;
        self.summary_text_color = defaults.summary_text_color;
        self.unclassified_color = defaults.unclassified_color;
        self.text_weight = defaults.text_weight;
        self.strong_text_weight = defaults.strong_text_weight;
        self.font_family = defaults.font_family;
        self.poc_width = defaults.poc_width;
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct FootprintSeriesOptions {
    pub aggregation: FootprintAggregationOptions,
    pub visual: FootprintVisualOptions,
}

/// One atomic chart presentation derived from a shared canonical trade stream.
#[derive(Clone, Debug, PartialEq)]
pub struct OrderFlowPresentationOptions {
    pub aggregation: FootprintAggregationOptions,
    pub visual: FootprintVisualOptions,
    pub show_footprint: bool,
}

/// Engine-issued identities for one order-flow presentation graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrderFlowPresentation {
    trade_stream: u64,
    footprint_series: Option<SeriesId>,
    ticks_per_row: u32,
    primary_series: SeriesId,
}

impl OrderFlowPresentation {
    #[must_use]
    pub const fn trade_stream(self) -> u64 {
        self.trade_stream
    }

    #[must_use]
    pub const fn footprint_series(self) -> Option<SeriesId> {
        self.footprint_series
    }

    #[must_use]
    pub const fn ticks_per_row(self) -> u32 {
        self.ticks_per_row
    }
}

impl Default for FootprintAggregationOptions {
    fn default() -> Self {
        Self {
            tick_size: 0.25,
            ticks_per_row: 1,
            bars: FootprintBarAggregation::default(),
            imbalance: FootprintImbalanceOptions::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
pub struct FootprintLevel {
    /// Exact integer row identity; `price == level * row size` is the row's lowest tick. Stored
    /// bars keep one row per instrument tick; presented bars group `ticks_per_row` of them.
    pub level: i64,
    pub price: f64,
    pub bid_volume: f64,
    pub ask_volume: f64,
    pub unknown_volume: f64,
    pub total_volume: f64,
    pub delta: f64,
    pub bid_imbalance: bool,
    pub ask_imbalance: bool,
    pub stacked_bid_imbalance: bool,
    pub stacked_ask_imbalance: bool,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct FootprintBar {
    /// Deterministic logical position within the canonical bar sequence. Unlike the display
    /// timestamp, this position remains distinct when several non-time bars open within one second.
    pub logical_index: u64,
    pub start_timestamp_micros: i64,
    pub end_timestamp_micros: i64,
    pub session_id: Option<u64>,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub bid_volume: f64,
    pub ask_volume: f64,
    pub unknown_volume: f64,
    pub total_volume: f64,
    pub delta: f64,
    pub delta_percent: f64,
    /// Highest running bar delta observed after applying each trade, with zero as the initial
    /// state. This deliberately cannot be reconstructed from final `delta`.
    pub max_delta: f64,
    /// Lowest running bar delta observed after applying each trade, with zero as the initial state.
    pub min_delta: f64,
    /// Session cumulative delta at the end of this bar.
    pub session_delta: f64,
    pub trade_count: u32,
    pub poc_level: i64,
    pub poc_price: f64,
    /// Sorted ascending by integer price level.
    pub levels: Vec<FootprintLevel>,
}

impl FootprintBar {
    fn clone_without_levels(&self) -> Self {
        Self {
            levels: Vec::new(),
            ..*self
        }
    }
}

/// Read-only view of the canonical logical bar domain produced by a trade aggregator. The view
/// intentionally keeps open/close microsecond times beside the logical index; callers must not
/// derive a non-time bar's horizontal identity by truncating either timestamp to whole seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct BarSequencePoint {
    pub logical_index: u64,
    pub open_timestamp_micros: i64,
    pub close_timestamp_micros: i64,
}

#[derive(Clone, Copy, Debug)]
pub struct BarSequence<'a> {
    bars: &'a [FootprintBar],
}

impl<'a> BarSequence<'a> {
    pub fn len(self) -> usize {
        self.bars.len()
    }

    pub fn is_empty(self) -> bool {
        self.bars.is_empty()
    }

    pub fn get(self, position: usize) -> Option<BarSequencePoint> {
        self.bars.get(position).map(|bar| BarSequencePoint {
            logical_index: bar.logical_index,
            open_timestamp_micros: bar.start_timestamp_micros,
            close_timestamp_micros: bar.end_timestamp_micros,
        })
    }

    pub fn iter(self) -> impl ExactSizeIterator<Item = BarSequencePoint> + 'a {
        self.bars.iter().map(|bar| BarSequencePoint {
            logical_index: bar.logical_index,
            open_timestamp_micros: bar.start_timestamp_micros,
            close_timestamp_micros: bar.end_timestamp_micros,
        })
    }
}

/// Mapping from a prior logical bar sequence to a rebuilt sequence. Common bars are matched by
/// their full-resolution open/close times in order, so duplicate whole-second labels do not
/// collapse into one identity. Anchors between common bars are mapped by the piecewise sequence
/// position and anchors outside the common extent extrapolate the nearest shift.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BarSequenceMapping {
    common_indices: Vec<(u64, u64)>,
}

impl BarSequenceMapping {
    pub fn between(old: BarSequence<'_>, new: BarSequence<'_>) -> Self {
        Self::between_iter(old.iter(), new.iter())
    }

    pub fn between_points(old: &[BarSequencePoint], new: &[BarSequencePoint]) -> Self {
        Self::between_iter(old.iter().copied(), new.iter().copied())
    }

    fn between_iter<I, J>(old: I, new: J) -> Self
    where
        I: IntoIterator<Item = BarSequencePoint>,
        J: IntoIterator<Item = BarSequencePoint>,
    {
        let mut common_indices: Vec<(u64, u64)> = Vec::new();
        let mut old = old.into_iter().peekable();
        let mut new = new.into_iter().peekable();
        while let (Some(&old_point), Some(&new_point)) = (old.peek(), new.peek()) {
            match (
                old_point.open_timestamp_micros,
                old_point.close_timestamp_micros,
            )
                .cmp(&(
                    new_point.open_timestamp_micros,
                    new_point.close_timestamp_micros,
                )) {
                std::cmp::Ordering::Less => {
                    old.next();
                }
                std::cmp::Ordering::Greater => {
                    new.next();
                }
                std::cmp::Ordering::Equal => {
                    let current = (old_point.logical_index, new_point.logical_index);
                    if common_indices.len() >= 2 {
                        let a = common_indices[common_indices.len() - 2];
                        let b = common_indices[common_indices.len() - 1];
                        let ab_old = (b.0 - a.0) as u128;
                        let ab_new = (b.1 - a.1) as u128;
                        let bc_old = (current.0 - b.0) as u128;
                        let bc_new = (current.1 - b.1) as u128;
                        if ab_old * bc_new == ab_new * bc_old {
                            if let Some(last) = common_indices.last_mut() {
                                *last = current;
                            }
                        } else {
                            common_indices.push(current);
                        }
                    } else {
                        common_indices.push(current);
                    }
                    old.next();
                    new.next();
                }
            }
        }
        Self { common_indices }
    }

    /// Mapping for a rebuild that kept the first `prefix` bars in place: the prefix maps to
    /// itself and only the replaced tails are compared, so the cost is bounded by the tails.
    pub(crate) fn with_shared_prefix(
        prefix: usize,
        old_tail: &[BarSequencePoint],
        new_tail: &[BarSequencePoint],
    ) -> Self {
        let tail = Self::between_points(old_tail, new_tail);
        let mut common_indices = Vec::with_capacity(tail.common_indices.len() + 2);
        if let Some(last) = prefix.checked_sub(1) {
            common_indices.push((0, 0));
            if last > 0 {
                common_indices.push((last as u64, last as u64));
            }
        }
        common_indices.extend(tail.common_indices);
        Self { common_indices }
    }

    pub fn is_empty(&self) -> bool {
        self.common_indices.is_empty()
    }

    pub fn map_logical_index(&self, logical_index: u64) -> Option<u64> {
        let first = *self.common_indices.first()?;
        let last = *self.common_indices.last()?;
        if logical_index <= first.0 {
            return Some(
                first
                    .1
                    .saturating_sub(first.0.saturating_sub(logical_index)),
            );
        }
        if logical_index >= last.0 {
            return Some(last.1.saturating_add(logical_index.saturating_sub(last.0)));
        }
        let upper = self
            .common_indices
            .partition_point(|&(old_index, _)| old_index < logical_index);
        let (old_left, new_left) = self.common_indices[upper - 1];
        let (old_right, new_right) = self.common_indices[upper];
        let old_span = (old_right - old_left) as u128;
        let new_span = (new_right - new_left) as u128;
        let offset = (logical_index - old_left) as u128;
        let mapped = (new_left as u128).saturating_add(offset * new_span / old_span);
        u64::try_from(mapped).ok()
    }

    /// Map a fractional logical anchor through the same piecewise sequence mapping used for
    /// integer bar identities. Fractional anchors remain in the interpolation space between
    /// their neighboring bars instead of being rounded to a row.
    pub fn map_logical(&self, logical: f64) -> f64 {
        if !logical.is_finite() || self.common_indices.is_empty() {
            return logical;
        }
        let upper = self
            .common_indices
            .partition_point(|&(old_index, _)| (old_index as f64) < logical);
        if let Some(&(old_index, new_index)) = self.common_indices.get(upper)
            && old_index as f64 == logical
        {
            return new_index as f64;
        }
        if upper == 0 {
            let (old_index, new_index) = self.common_indices[0];
            return new_index as f64 + logical - old_index as f64;
        }
        if upper == self.common_indices.len() {
            let (old_index, new_index) = self.common_indices[upper - 1];
            return new_index as f64 + logical - old_index as f64;
        }
        let (old_left, new_left) = self.common_indices[upper - 1];
        let (old_right, new_right) = self.common_indices[upper];
        let fraction = (logical - old_left as f64) / (old_right - old_left) as f64;
        new_left as f64 + fraction * (new_right - new_left) as f64
    }

    pub fn rebase_anchor(
        &self,
        anchor: BarSequencePoint,
        new: BarSequence<'_>,
    ) -> Option<BarSequencePoint> {
        let logical_index = self.map_logical_index(anchor.logical_index)?;
        new.iter()
            .find(|point| point.logical_index == logical_index)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FootprintWorkStats {
    pub incremental_ticks: usize,
    pub historical_rebuilds: usize,
    pub rebuilt_ticks: usize,
    /// Late prints and corrections that fell inside sealed history and were not applied.
    pub skipped_sealed_trades: usize,
}

/// Outcome of joining an older tape page to the front of a stream's history.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistoryPrefixStats {
    pub accepted_trades: usize,
    /// Prints at or after the start of the retained history, or repeats of retained trade ids.
    pub skipped_trades: usize,
    /// The history accepts no older trades: its oldest bars were evicted, earlier or because
    /// this page reached the session or memory budget. Hosts stop paging further back.
    pub history_full: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FootprintError {
    InvalidTradeStreamKey,
    TradeStreamCapacity,
    UnknownTradeStream(u64),
    TradeStreamInUse(u64),
    InvalidTickSize,
    InvalidAggregation,
    InvalidImbalance,
    InvalidVisualOptions,
    InvalidTimeAndSalesOptions,
    InvalidTimestamp { index: usize },
    InvalidPrice { index: usize },
    OffGridPrice { index: usize },
    InvalidVolume { index: usize },
    InvalidQuote { index: usize },
    DuplicateTradeId { trade_id: u64 },
    UnsupportedChartAggregation,
    SequenceDomainInUse,
    ProjectionTimeCollision,
    UnsupportedTradeBarSeries(SeriesId),
    UnknownSeries(SeriesId),
    StaleSeries(SeriesId),
}

impl core::fmt::Display for FootprintError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidTradeStreamKey => write!(f, "trade stream key is empty or too long"),
            Self::TradeStreamCapacity => write!(f, "trade stream capacity is exhausted"),
            Self::UnknownTradeStream(id) => write!(f, "unknown trade stream {id}"),
            Self::TradeStreamInUse(id) => write!(f, "trade stream {id} still has dependents"),
            Self::InvalidTickSize => write!(f, "tick_size must be finite and greater than zero"),
            Self::InvalidAggregation => write!(f, "footprint bar aggregation is invalid"),
            Self::InvalidImbalance => write!(f, "footprint imbalance options are invalid"),
            Self::InvalidVisualOptions => write!(f, "footprint visual options are invalid"),
            Self::InvalidTimeAndSalesOptions => write!(f, "time-and-sales options are invalid"),
            Self::InvalidTimestamp { index } => write!(f, "trade {index} has an invalid timestamp"),
            Self::InvalidPrice { index } => write!(f, "trade {index} has an invalid price"),
            Self::OffGridPrice { index } => {
                write!(f, "trade {index} price is not aligned to tick_size")
            }
            Self::InvalidVolume { index } => write!(f, "trade {index} has an invalid volume"),
            Self::InvalidQuote { index } => write!(f, "trade {index} has an invalid bid/ask quote"),
            Self::DuplicateTradeId { trade_id } => {
                write!(f, "trade_id {trade_id} appears more than once")
            }
            Self::UnsupportedChartAggregation => write!(
                f,
                "chart footprint series currently require whole-second aligned time bars"
            ),
            Self::SequenceDomainInUse => write!(
                f,
                "a chart can own only one independent non-time bar sequence"
            ),
            Self::ProjectionTimeCollision => write!(
                f,
                "two footprint bars resolve to the same canonical chart second"
            ),
            Self::UnsupportedTradeBarSeries(id) => write!(
                f,
                "series {id} must be a candlestick or OHLC bar presentation"
            ),
            Self::UnknownSeries(id) => write!(f, "unknown series id {id}"),
            Self::StaleSeries(id) => write!(f, "stale series id {id}"),
        }
    }
}

impl std::error::Error for FootprintError {}

#[derive(Clone, Debug)]
struct StoredTrade {
    event: FootprintTrade,
    input_order: u64,
    classified_side: AggressorSide,
}

#[derive(Clone, Copy, Debug, Default)]
struct RebuildSeed {
    last_trade_price: Option<f64>,
    last_classified_side: AggressorSide,
    active_session: Option<Option<u64>>,
    session_delta: f64,
}

#[derive(Clone, Debug)]
struct ReplayCheckpoint {
    trade_count: usize,
    bars_len: usize,
    active_bar: Option<FootprintBar>,
    last_trade_price: Option<f64>,
    last_classified_side: AggressorSide,
    active_session: Option<Option<u64>>,
    session_delta: f64,
}

/// Authoritative tick tape plus its reusable derived footprint bars.
///
/// Bars form two tiers. The leading `sealed_bars` are final history whose raw trades were
/// released; every later bar is derived from the retained raw tape and can be rebuilt from it.
/// Levels are stored at the instrument tick, so `ticks_per_row` only groups rows for display.
#[derive(Clone, Debug)]
pub struct FootprintAggregator {
    options: FootprintAggregationOptions,
    trades: Vec<StoredTrade>,
    trade_ids: HashMap<u64, usize>,
    bars: Vec<FootprintBar>,
    next_input_order: u64,
    rebuild_seed: RebuildSeed,
    last_trade_price: Option<f64>,
    last_classified_side: AggressorSide,
    active_session: Option<Option<u64>>,
    session_delta: f64,
    work: FootprintWorkStats,
    revision: u64,
    replay_clock_micros: Option<i64>,
    replay_checkpoints: Vec<ReplayCheckpoint>,
    sealed_bars: usize,
    /// Bytes held by the sealed bars, maintained as bars are sealed, joined and evicted.
    sealed_bytes: usize,
    /// Canonical order key of the first raw trade when bars were last sealed. Events sorting
    /// before it belong to sealed history and are skipped instead of rewriting final bars.
    sealed_floor: Option<(i64, u64, u64)>,
    /// Earliest trade time covered by sealed history, so an older page never overlaps it.
    sealed_start_micros: Option<i64>,
    /// Oldest bars were evicted, so the history can no longer be extended further back.
    history_truncated: bool,
    /// Raw trades released by sealing since the tape was last replaced.
    released_trades: u64,
    /// Bar-zero position offset: grows as bars are evicted, shrinks as history is prepended.
    bar_origin: i64,
    /// Incremented whenever the whole tape is replaced.
    tape_epoch: u64,
}

fn bar_bytes(bar: &FootprintBar) -> usize {
    core::mem::size_of::<FootprintBar>()
        + bar.levels.capacity() * core::mem::size_of::<FootprintLevel>()
}

#[derive(Clone, Debug)]
pub(crate) struct FootprintSeriesState {
    pub trade_stream_id: u64,
    pub visual: FootprintVisualOptions,
    /// Candlestick or OHLC bar series whose rows the footprint presents as placeholder clusters
    /// wherever it has no order-flow bar, so OHLC-only history keeps the footprint structure.
    pub history_series: Option<SeriesId>,
    /// Automatic-row merge shown by the last frame, the hysteresis anchor for the next one.
    /// Frame construction only reads the engine, so the anchor is a frame-written cell.
    pub row_merge: core::cell::Cell<Option<RowMergeMemory>>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TradeBarDependent {
    pub series_id: SeriesId,
    pub applied_revision: u64,
    pub rebuilds: u64,
    pub incremental_updates: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FootprintUpdateKind {
    Tip,
    Historical,
}

impl FootprintAggregator {
    pub fn new(options: FootprintAggregationOptions) -> Result<Self, FootprintError> {
        validate_options(options)?;
        Ok(Self {
            options,
            trades: Vec::new(),
            trade_ids: HashMap::new(),
            bars: Vec::new(),
            next_input_order: 0,
            rebuild_seed: RebuildSeed::default(),
            last_trade_price: None,
            last_classified_side: AggressorSide::Unknown,
            active_session: None,
            session_delta: 0.0,
            work: FootprintWorkStats::default(),
            revision: 1,
            replay_clock_micros: None,
            replay_checkpoints: Vec::new(),
            sealed_bars: 0,
            sealed_bytes: 0,
            sealed_floor: None,
            sealed_start_micros: None,
            history_truncated: false,
            released_trades: 0,
            bar_origin: 0,
            tape_epoch: 0,
        })
    }

    pub fn options(&self) -> FootprintAggregationOptions {
        self.options
    }

    /// Stored bars visible at the replay clock. Levels are at the instrument tick; see
    /// [`Self::presented_bar`] for rows grouped by `ticks_per_row`.
    pub fn bars(&self) -> &[FootprintBar] {
        &self.bars[..self.visible_bar_count()]
    }

    /// One stored bar with its levels grouped into `ticks_per_row` display rows.
    pub fn presented_bar<'a>(&self, bar: &'a FootprintBar) -> std::borrow::Cow<'a, FootprintBar> {
        if self.options.ticks_per_row > 1 {
            std::borrow::Cow::Owned(merged_footprint_bar(
                bar,
                self.options.ticks_per_row,
                self.options.imbalance,
                self.options.row_size(),
            ))
        } else {
            std::borrow::Cow::Borrowed(bar)
        }
    }

    /// Leading bars that are final history: their raw trades were released.
    pub fn sealed_bar_count(&self) -> usize {
        self.sealed_bars.min(self.bars().len())
    }

    /// Stored bars hidden because the replay clock sits inside sealed history. Sealed bars
    /// carry no trades, so replay reveals them bar by bar as the clock passes their close.
    fn hidden_bar_count(&self) -> usize {
        self.bars.len() - self.visible_bar_count()
    }

    fn visible_bar_count(&self) -> usize {
        match self.replay_clock_micros {
            Some(clock) if self.bars.len() == self.sealed_bars => self
                .bars
                .partition_point(|bar| bar.end_timestamp_micros <= clock),
            _ => self.bars.len(),
        }
    }

    /// Time of the oldest trade the history covers, sealed or raw. Older backfill pages join in
    /// front of it through [`ChartEngine::prepend_order_flow_history`].
    pub fn history_start_micros(&self) -> Option<i64> {
        if self.sealed_bars > 0 {
            self.sealed_start_micros
        } else {
            self.trades
                .first()
                .map(|trade| trade.event.timestamp_micros)
        }
    }

    /// Whether older history can still be joined in front; false once the oldest bars were
    /// evicted to keep the session or memory budget.
    pub fn accepts_older_history(&self) -> bool {
        !self.history_truncated
    }

    /// Logical bar positions and their full-resolution temporal bounds. This is the boundary that
    /// future non-time axes and drawing rebasing consume; the existing whole-second projection is
    /// deliberately kept separate until that axis is chart-integrated.
    pub fn bar_sequence(&self) -> BarSequence<'_> {
        BarSequence { bars: self.bars() }
    }

    pub fn trades(&self) -> impl ExactSizeIterator<Item = &FootprintTrade> {
        self.trades[..self.visible_trade_count()]
            .iter()
            .map(|trade| &trade.event)
    }

    pub(crate) fn classified_trades(
        &self,
    ) -> impl ExactSizeIterator<Item = (&FootprintTrade, AggressorSide)> {
        self.classified_trades_from(0)
    }

    pub(crate) fn classified_trades_from(
        &self,
        from: usize,
    ) -> impl ExactSizeIterator<Item = (&FootprintTrade, AggressorSide)> {
        let end = self.visible_trade_count();
        self.trades[from.min(end)..end]
            .iter()
            .map(|trade| (&trade.event, trade.classified_side))
    }

    pub fn work_stats(&self) -> FootprintWorkStats {
        self.work
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn replay_clock_micros(&self) -> Option<i64> {
        self.replay_clock_micros
    }

    pub fn set_replay_clock_micros(
        &mut self,
        clock_micros: Option<i64>,
    ) -> Result<ReplaySeekStats, FootprintError> {
        if clock_micros
            .is_some_and(|clock| !(MIN_TIMESTAMP_MICROS..=MAX_TIMESTAMP_MICROS).contains(&clock))
        {
            return Err(FootprintError::InvalidTimestamp { index: 0 });
        }
        let previous_clock_micros = self.replay_clock_micros;
        if previous_clock_micros == clock_micros {
            return Ok(ReplaySeekStats {
                previous_clock_micros,
                clock_micros,
                visible_trades: self.visible_trade_count(),
                rebuilt_trades: 0,
                incremental_trades: 0,
            });
        }
        let previously_visible = self.visible_trade_count();
        self.replay_clock_micros = clock_micros;
        let visible_trades = self.visible_trade_count();
        if previous_clock_micros.is_some() && visible_trades >= previously_visible {
            for index in previously_visible..visible_trades {
                let stored = self.trades[index].clone();
                self.apply_classified_trade(&stored.event, stored.classified_side);
                self.maybe_record_replay_checkpoint(index + 1);
            }
            let incremental_trades = visible_trades - previously_visible;
            self.work.incremental_ticks = self
                .work
                .incremental_ticks
                .saturating_add(incremental_trades);
            self.revision = self.revision.saturating_add(1);
            return Ok(ReplaySeekStats {
                previous_clock_micros,
                clock_micros,
                visible_trades,
                rebuilt_trades: 0,
                incremental_trades,
            });
        }
        let rebuilt_trades = self.rebuild_visible_from_checkpoint(visible_trades);
        self.revision = self.revision.saturating_add(1);
        Ok(ReplaySeekStats {
            previous_clock_micros,
            clock_micros,
            visible_trades,
            rebuilt_trades,
            incremental_trades: 0,
        })
    }

    fn visible_trade_count(&self) -> usize {
        self.replay_clock_micros.map_or(self.trades.len(), |clock| {
            self.trades
                .partition_point(|trade| trade.event.timestamp_micros <= clock)
        })
    }

    /// The replay clock that completes the next bar after `clock`: the partly revealed bar if the
    /// clock sits inside one, else the bar that follows. Bar boundaries come from the same rule
    /// that builds bars, so time, trade, volume, and range bars all step one bar at a time. A
    /// clock cannot split equal-timestamp prints, so such prints reveal together.
    pub(crate) fn replay_next_bar_close(&self, clock: i64) -> Option<i64> {
        if self.bars.len() == self.sealed_bars {
            return self
                .bars
                .iter()
                .map(|bar| bar.end_timestamp_micros)
                .find(|&end| end > clock);
        }
        let from = self
            .trades
            .partition_point(|trade| trade.event.timestamp_micros <= clock);
        // The visible forming bar seeds the walk only when it was projected at this clock.
        let mut probe = self.replay_visible_probe(clock);
        let mut last = None;
        for stored in &self.trades[from..] {
            let trade = &stored.event;
            if probe
                .as_ref()
                .is_none_or(|bar| self.must_start_bar(bar, trade))
            {
                if last.is_some() {
                    return last;
                }
                probe = Some(FootprintBar {
                    start_timestamp_micros: match self.options.bars {
                        FootprintBarAggregation::Time {
                            interval_micros,
                            anchor_micros,
                        } => aligned_bucket_start(
                            trade.timestamp_micros,
                            interval_micros as i64,
                            anchor_micros,
                        ),
                        _ => trade.timestamp_micros,
                    },
                    session_id: trade.session_id,
                    high: trade.price,
                    low: trade.price,
                    ..FootprintBar::default()
                });
            }
            replay_probe_add(
                probe
                    .as_mut()
                    .expect("a walked trade always owns a probe bar"),
                trade,
            );
            last = Some(trade.timestamp_micros);
        }
        last
    }

    /// The clock that completes the newest bar visible at `clock`: the prints that would still
    /// join it are revealed, the next bar stays hidden. Answers only for the clock this stream is
    /// projected at.
    pub(crate) fn replay_forming_bar_close(&self, clock: i64) -> Option<i64> {
        let mut probe = self.replay_visible_probe(clock)?;
        let mut close = self.bars().last()?.end_timestamp_micros;
        if self.bars.len() == self.sealed_bars {
            return Some(close);
        }
        let from = self
            .trades
            .partition_point(|trade| trade.event.timestamp_micros <= clock);
        for stored in &self.trades[from..] {
            let trade = &stored.event;
            if self.must_start_bar(&probe, trade) {
                break;
            }
            replay_probe_add(&mut probe, trade);
            close = trade.timestamp_micros;
        }
        Some(close)
    }

    /// The newest visible bar as a boundary probe, when this stream is projected at `clock`.
    fn replay_visible_probe(&self, clock: i64) -> Option<FootprintBar> {
        if self.replay_clock_micros != Some(clock) {
            return None;
        }
        self.bars().last().map(|bar| FootprintBar {
            start_timestamp_micros: bar.start_timestamp_micros,
            session_id: bar.session_id,
            high: bar.high,
            low: bar.low,
            total_volume: bar.total_volume,
            trade_count: bar.trade_count,
            ..FootprintBar::default()
        })
    }

    /// The replay clock that hides the newest visible bar while keeping at least one bar.
    /// Answers only for the clock this stream is projected at.
    pub(crate) fn replay_previous_bar_clock(&self, clock: i64) -> Option<i64> {
        if self.replay_clock_micros != Some(clock) {
            return None;
        }
        let bars = self.bars();
        if bars.len() < 2 {
            return None;
        }
        let last = bars.last()?;
        if self.bars.len() == self.sealed_bars {
            // Sealed bars reveal at their close, so the previous close keeps that bar visible.
            return Some(bars[bars.len() - 2].end_timestamp_micros);
        }
        Some(last.start_timestamp_micros.saturating_sub(1))
    }

    /// The clock that completes the time bar containing `time_micros`; `None` for non-time bars
    /// or an empty bucket.
    pub(crate) fn replay_time_bar_close(&self, time_micros: i64) -> Option<i64> {
        let FootprintBarAggregation::Time {
            interval_micros,
            anchor_micros,
        } = self.options.bars
        else {
            return None;
        };
        let start = aligned_bucket_start(time_micros, interval_micros as i64, anchor_micros);
        let end = start.saturating_add(interval_micros as i64);
        if let Some(bar) = self.bars[..self.sealed_bars]
            .iter()
            .find(|bar| bar.start_timestamp_micros == start)
        {
            return Some(bar.end_timestamp_micros);
        }
        let upper = self
            .trades
            .partition_point(|trade| trade.event.timestamp_micros < end);
        let newest = self.trades[..upper].last()?.event.timestamp_micros;
        (newest >= start).then_some(newest)
    }

    /// The earliest clock showing one bar and the clock showing all retained history.
    pub(crate) fn replay_bounds(&self) -> Option<(i64, i64)> {
        let first = self
            .bars
            .first()
            .filter(|_| self.sealed_bars > 0)
            .map(|bar| bar.end_timestamp_micros)
            .or_else(|| {
                self.trades
                    .first()
                    .map(|trade| trade.event.timestamp_micros)
            })?;
        let last = self
            .trades
            .last()
            .map(|trade| trade.event.timestamp_micros)
            .or_else(|| self.bars.last().map(|bar| bar.end_timestamp_micros))?;
        Some((first, last.max(first)))
    }

    pub fn reset_work_stats(&mut self) {
        self.work = FootprintWorkStats::default();
    }

    pub fn capacity_bytes(&self) -> usize {
        self.trades.capacity() * core::mem::size_of::<StoredTrade>()
            + self.trade_ids.capacity() * core::mem::size_of::<(u64, usize)>()
            + (self.bars.capacity() - self.bars.len()) * core::mem::size_of::<FootprintBar>()
            + self.replay_checkpoints.capacity() * core::mem::size_of::<ReplayCheckpoint>()
            + self.sealed_bytes
            + self.bars[self.sealed_bars..]
                .iter()
                .map(bar_bytes)
                .sum::<usize>()
            + self
                .replay_checkpoints
                .iter()
                .filter_map(|checkpoint| checkpoint.active_bar.as_ref())
                .map(|bar| bar.levels.capacity() * core::mem::size_of::<FootprintLevel>())
                .sum::<usize>()
    }

    /// Oldest raw bars to seal so the raw tape fits `ceiling` less the retention hysteresis
    /// margin; zero when the tape is within the ceiling. The forming bar is never sealed.
    pub(crate) fn bars_to_seal(&self, ceiling: usize) -> usize {
        if self.trades.len() <= ceiling {
            return 0;
        }
        let budget = ceiling - ceiling / crate::CAP_TRIM_MARGIN_DIVISOR;
        // Trades masked by a replay clock follow the last bar and are never sealed.
        let mut retained = self.trades.len() - self.visible_trade_count();
        let raw = &self.bars[self.sealed_bars..];
        let mut keep = 0;
        for bar in raw.iter().rev() {
            retained = retained.saturating_add(bar.trade_count as usize);
            if keep > 0 && retained > budget {
                break;
            }
            keep += 1;
        }
        raw.len() - keep
    }

    /// Raw trades owned by the oldest `count` raw bars.
    pub(crate) fn raw_trades_of_bars(&self, count: usize) -> usize {
        let start = self.sealed_bars.min(self.bars.len());
        let end = start.saturating_add(count).min(self.bars.len());
        self.bars[start..end]
            .iter()
            .map(|bar| bar.trade_count as usize)
            .sum()
    }

    /// Newest bars to keep so sealed history spans at most `max_sessions` sessions and the
    /// stream fits `max_bytes` less the retention hysteresis margin, or `None` when nothing has
    /// to go. Only sealed bars are evicted, and none while replay hides part of the history.
    pub(crate) fn bars_within_history_budget(
        &self,
        max_sessions: usize,
        max_bytes: usize,
    ) -> Option<usize> {
        if self.sealed_bars == 0 || self.hidden_bar_count() > 0 {
            return None;
        }
        let mut evict = 0;
        let mut sessions = 0;
        let mut current = None;
        for (index, bar) in self.bars.iter().enumerate().rev() {
            if current != Some(bar.session_id) {
                current = Some(bar.session_id);
                sessions += 1;
                if sessions > max_sessions {
                    evict = index + 1;
                    break;
                }
            }
        }
        let mut evict = evict.min(self.sealed_bars);
        let total = self.capacity_bytes();
        if total > max_bytes {
            let target = max_bytes - max_bytes / crate::CAP_TRIM_MARGIN_DIVISOR;
            // Only level storage is certainly released; the bar slots may stay as capacity.
            let level_bytes =
                |bar: &FootprintBar| bar.levels.capacity() * core::mem::size_of::<FootprintLevel>();
            let mut freed = self.bars[..evict].iter().map(level_bytes).sum::<usize>();
            while evict < self.sealed_bars && total - freed > target {
                freed += level_bytes(&self.bars[evict]);
                evict += 1;
            }
        }
        (evict > 0).then(|| self.bars.len() - evict)
    }

    /// Release the raw trades of the oldest `count` raw bars and keep those bars as final
    /// history. Returns the number of trades released.
    pub(crate) fn seal_bars(&mut self, count: usize) -> usize {
        let count = count.min(self.bars.len() - self.sealed_bars);
        if count == 0 {
            return 0;
        }
        let end = self.sealed_bars + count;
        // Visible trades are aggregated in tape order, each into exactly one bar, so the sealed
        // bars own exactly the leading trades they count.
        let trade_start = self.raw_trades_of_bars(count);
        if self.sealed_bars == 0 {
            self.sealed_start_micros = self
                .trades
                .first()
                .map(|trade| trade.event.timestamp_micros);
        }
        let mut seed = self.rebuild_seed;
        for stored in &self.trades[..trade_start] {
            let trade = &stored.event;
            if seed.active_session != Some(trade.session_id) {
                seed.active_session = Some(trade.session_id);
                seed.session_delta = 0.0;
            }
            let side = stored.classified_side;
            seed.last_trade_price = Some(trade.price);
            if side != AggressorSide::Unknown {
                seed.last_classified_side = side;
            }
            seed.session_delta += match side {
                AggressorSide::Buy => trade.volume,
                AggressorSide::Sell => -trade.volume,
                AggressorSide::Unknown => 0.0,
            };
        }
        self.rebuild_seed = seed;
        self.trades.drain(..trade_start);
        // Appends past a power-of-two tape double its capacity. Keep twice the retention
        // hysteresis as headroom so steady trims reuse the allocation instead of holding the
        // doubled one; the shrink is a no-op once the capacity already fits.
        let headroom = self.trades.len() / crate::CAP_TRIM_MARGIN_DIVISOR * 2;
        self.trades.shrink_to(self.trades.len() + headroom);
        self.sealed_bytes += self.bars[self.sealed_bars..end]
            .iter()
            .map(bar_bytes)
            .sum::<usize>();
        self.sealed_bars = end;
        self.sealed_floor = self.trades.first().map(trade_order_key);
        // Checkpoints inside the raw suffix stay valid once rebased onto the new tape start, so
        // later late events and backward replay seeks keep their bounded restart points.
        self.replay_checkpoints.retain_mut(|checkpoint| {
            if checkpoint.trade_count < trade_start {
                return false;
            }
            checkpoint.trade_count -= trade_start;
            true
        });
        self.reindex_trade_ids();
        self.released_trades = self.released_trades.saturating_add(trade_start as u64);
        self.revision = self.revision.saturating_add(1);
        trade_start
    }

    /// Drop the oldest `count` sealed bars. The raw tape and session state are untouched.
    pub(crate) fn evict_sealed_bars(&mut self, count: usize) {
        let count = count.min(self.sealed_bars);
        if count == 0 {
            return;
        }
        self.sealed_bytes -= self.bars[..count].iter().map(bar_bytes).sum::<usize>();
        self.sealed_bars -= count;
        self.bars.drain(..count);
        let headroom = self.bars.len() / crate::CAP_TRIM_MARGIN_DIVISOR * 2;
        self.bars.shrink_to(self.bars.len() + headroom);
        for (index, bar) in self.bars.iter_mut().enumerate() {
            bar.logical_index = index as u64;
        }
        let evicted = count as u64;
        self.replay_checkpoints.retain_mut(|checkpoint| {
            if checkpoint.bars_len < count {
                return false;
            }
            checkpoint.bars_len -= count;
            if let Some(active) = &mut checkpoint.active_bar {
                active.logical_index = active.logical_index.saturating_sub(evicted);
            }
            true
        });
        self.bar_origin = self.bar_origin.saturating_add(count as i64);
        // The released trades of the remaining sealed bars are gone, so their opening time is
        // the closest bound left on the history start.
        self.sealed_start_micros = self.bars.first().map(|bar| bar.start_timestamp_micros);
        self.history_truncated = true;
        self.revision = self.revision.saturating_add(1);
    }

    /// Change the display rows and imbalance rules. Levels are stored per tick, so only the
    /// derived imbalance flags are recomputed, in place, without replaying any trade.
    pub(crate) fn set_row_options(
        &mut self,
        ticks_per_row: u32,
        imbalance: FootprintImbalanceOptions,
    ) -> Result<bool, FootprintError> {
        let next = FootprintAggregationOptions {
            ticks_per_row,
            imbalance,
            ..self.options
        };
        validate_options(next)?;
        if next == self.options {
            return Ok(false);
        }
        let imbalance_changed = next.imbalance != self.options.imbalance;
        self.options = next;
        if imbalance_changed {
            let bars = self.bars.iter_mut().chain(
                self.replay_checkpoints
                    .iter_mut()
                    .filter_map(|checkpoint| checkpoint.active_bar.as_mut()),
            );
            for bar in bars {
                recompute_bar_derived(bar, imbalance);
            }
        }
        self.revision = self.revision.saturating_add(1);
        Ok(true)
    }

    /// Join an older tape page to the front of the history. While no bar is sealed the page
    /// joins the raw tape, which is rebuilt exactly. Once history is sealed, the page is
    /// aggregated on its own and its bars become sealed history: the boundary time bar is joined
    /// exactly, the first session's cumulative delta is carried forward, and an unknown-aggressor
    /// print at the old front keeps the classification it already had. A page joined to sealed
    /// history is returned with its own trades and bars, for studies that derive from trades.
    pub(crate) fn prepend_history(
        &mut self,
        input: Vec<FootprintTrade>,
    ) -> Result<HistoryPrefixStats, FootprintError> {
        validate_trade_batch(self.options, &input)?;
        let total = input.len();
        if self.history_truncated {
            let stats = HistoryPrefixStats {
                accepted_trades: 0,
                skipped_trades: total,
                history_full: true,
            };
            return Ok(stats);
        }
        let start = self.history_start_micros();
        let prefix = input
            .into_iter()
            .filter(|trade| {
                start.is_none_or(|start| trade.timestamp_micros < start)
                    && trade
                        .trade_id
                        .is_none_or(|trade_id| !self.trade_ids.contains_key(&trade_id))
            })
            .collect::<Vec<_>>();
        let mut stats = HistoryPrefixStats {
            accepted_trades: prefix.len(),
            skipped_trades: total - prefix.len(),
            history_full: false,
        };
        if prefix.is_empty() {
            return Ok(stats);
        }
        if self.sealed_bars == 0 {
            let base = self.next_input_order;
            let mut trades = prefix
                .into_iter()
                .enumerate()
                .map(|(index, event)| StoredTrade {
                    event,
                    input_order: base.saturating_add(index as u64),
                    classified_side: AggressorSide::Unknown,
                })
                .collect::<Vec<_>>();
            trades.sort_by_key(trade_order_key);
            self.next_input_order = base.saturating_add(trades.len() as u64);
            trades.append(&mut self.trades);
            self.trades = trades;
            self.reindex_trade_ids();
            self.rebuild();
        } else {
            let dropped = self.prepend_sealed_history(prefix)?;
            stats.accepted_trades -= dropped;
            stats.skipped_trades += dropped;
        }
        self.revision = self.revision.saturating_add(1);
        Ok(stats)
    }

    /// Returns the prefix trades dropped because their bar collides with a different session.
    fn prepend_sealed_history(
        &mut self,
        prefix: Vec<FootprintTrade>,
    ) -> Result<usize, FootprintError> {
        let mut page = FootprintAggregator::new(self.options)?;
        page.set_trades(prefix)?;
        let page_start = page
            .trades
            .first()
            .map(|trade| trade.event.timestamp_micros);
        let mut bars = page.bars.clone();
        let mut dropped = 0;
        if let Some(session) = page.active_session {
            self.shift_leading_session_delta(session, page.session_delta);
        }
        let time_bars = matches!(self.options.bars, FootprintBarAggregation::Time { .. });
        if time_bars
            && let Some(first) = self.bars.first()
            && bars
                .last()
                .is_some_and(|last| last.start_timestamp_micros == first.start_timestamp_micros)
            && let Some(last) = bars.pop()
        {
            if last.session_id == first.session_id {
                let before = bar_bytes(first);
                let joined = joined_footprint_bar(&last, first, self.options.imbalance);
                self.sealed_bytes = self.sealed_bytes - before + bar_bytes(&joined);
                self.bars[0] = joined;
            } else {
                dropped = last.trade_count as usize;
            }
        }
        let added = bars.len();
        self.sealed_bytes += bars.iter().map(bar_bytes).sum::<usize>();
        bars.append(&mut self.bars);
        self.bars = bars;
        for (index, bar) in self.bars.iter_mut().enumerate() {
            bar.logical_index = index as u64;
        }
        for checkpoint in &mut self.replay_checkpoints {
            checkpoint.bars_len += added;
            if let Some(active) = &mut checkpoint.active_bar {
                active.logical_index = active.logical_index.saturating_add(added as u64);
            }
        }
        self.sealed_bars += added;
        self.bar_origin = self.bar_origin.saturating_sub(added as i64);
        self.sealed_start_micros = page_start;
        Ok(dropped)
    }

    /// Carry an older page's closing session delta into the leading bars of the same session,
    /// and into every replay state positioned inside that run.
    fn shift_leading_session_delta(&mut self, session: Option<u64>, shift: f64) {
        if shift == 0.0
            || self
                .bars
                .first()
                .is_none_or(|bar| bar.session_id != session)
        {
            return;
        }
        let run = self
            .bars
            .iter()
            .take_while(|bar| bar.session_id == session)
            .count();
        for bar in &mut self.bars[..run] {
            bar.session_delta += shift;
        }
        if self.sealed_bars <= run && self.rebuild_seed.active_session == Some(session) {
            self.rebuild_seed.session_delta += shift;
        }
        for checkpoint in &mut self.replay_checkpoints {
            if checkpoint.bars_len <= run && checkpoint.active_session == Some(session) {
                checkpoint.session_delta += shift;
                if let Some(active) = &mut checkpoint.active_bar {
                    active.session_delta += shift;
                }
            }
        }
        if self.bars.len() <= run && self.active_session == Some(session) {
            self.session_delta += shift;
        }
    }

    /// Atomically replace the tape, sort it by feed order, and reconstruct every derived bar.
    pub fn set_trades(&mut self, input: Vec<FootprintTrade>) -> Result<(), FootprintError> {
        validate_trade_batch(self.options, &input)?;
        let base = self.next_input_order;
        let mut trades = input
            .into_iter()
            .enumerate()
            .map(|(index, event)| StoredTrade {
                event,
                input_order: base.saturating_add(index as u64),
                classified_side: AggressorSide::Unknown,
            })
            .collect::<Vec<_>>();
        trades.sort_by_key(trade_order_key);
        self.next_input_order = base.saturating_add(trades.len() as u64);
        self.trades = trades;
        self.reindex_trade_ids();
        self.rebuild_seed = RebuildSeed::default();
        self.sealed_bars = 0;
        self.sealed_bytes = 0;
        self.sealed_floor = None;
        self.sealed_start_micros = None;
        self.history_truncated = false;
        self.released_trades = 0;
        self.bar_origin = 0;
        self.tape_epoch = self.tape_epoch.wrapping_add(1);
        self.rebuild();
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Append a live event in O(current-bar levels) when it is at the tape tip. A late event or a
    /// provider correction is inserted in canonical order and triggers deterministic historical
    /// reconstruction instead of corrupting Max/Min Delta paths.
    pub fn update_trade(
        &mut self,
        event: FootprintTrade,
    ) -> Result<FootprintUpdateKind, FootprintError> {
        self.update_trades(vec![event])
    }

    /// Atomically apply a provider batch. Monotonic new events retain the incremental path;
    /// corrections or late events merge into the final canonical tape and rebuild exactly once.
    pub fn update_trades(
        &mut self,
        input: Vec<FootprintTrade>,
    ) -> Result<FootprintUpdateKind, FootprintError> {
        self.apply_trades(input).map(|(kind, _)| kind)
    }

    /// [`Self::update_trades`] plus the first bar index whose derived state may have changed.
    /// A late event or correction rebuilds from the newest replay checkpoint preceding it, so
    /// its cost is bounded by its distance from the tip rather than by the retained tape.
    pub(crate) fn apply_trades(
        &mut self,
        input: Vec<FootprintTrade>,
    ) -> Result<(FootprintUpdateKind, usize), FootprintError> {
        validate_trade_batch(self.options, &input)?;
        let tip_bar = self.bars.len().saturating_sub(1);
        if input.is_empty() {
            return Ok((FootprintUpdateKind::Tip, tip_bar));
        }
        if self.batch_is_tip(&input) {
            for event in input {
                let classified_side =
                    classify_aggressor(&event, self.last_trade_price, self.last_classified_side);
                let stored = StoredTrade {
                    event,
                    input_order: self.next_input_order,
                    classified_side,
                };
                self.next_input_order = self.next_input_order.saturating_add(1);
                if self
                    .replay_clock_micros
                    .is_none_or(|clock| stored.event.timestamp_micros <= clock)
                {
                    self.apply_classified_trade(&stored.event, stored.classified_side);
                    self.maybe_record_replay_checkpoint(self.trades.len() + 1);
                }
                if let Some(trade_id) = stored.event.trade_id {
                    self.trade_ids.insert(trade_id, self.trades.len());
                }
                self.trades.push(stored);
                self.work.incremental_ticks += 1;
            }
            self.revision = self.revision.saturating_add(1);
            return Ok((FootprintUpdateKind::Tip, tip_bar));
        }

        // Every retained trade before the earliest canonical position touched by the batch keeps
        // its index and order, so only the tail from there is re-sorted and re-indexed.
        let mut first_changed = self.trades.len();
        let mut next_input_order = self.next_input_order;
        let mut stored = Vec::with_capacity(input.len());
        for event in input {
            let replaced = event
                .trade_id
                .and_then(|trade_id| self.trade_ids.get(&trade_id).copied());
            let input_order = replaced.map_or(next_input_order, |position| {
                self.trades[position].input_order
            });
            let key = (
                event.timestamp_micros,
                event.sequence.unwrap_or(u64::MAX),
                input_order,
            );
            // Sealed bars are final: a print or correction that sorts into them is not applied.
            if self.sealed_floor.is_some_and(|floor| key < floor) {
                self.work.skipped_sealed_trades += 1;
                continue;
            }
            match replaced {
                Some(position) => first_changed = first_changed.min(position),
                None => next_input_order = next_input_order.saturating_add(1),
            }
            first_changed = first_changed.min(
                self.trades
                    .partition_point(|trade| trade_order_key(trade) < key),
            );
            stored.push((
                replaced,
                StoredTrade {
                    event,
                    input_order,
                    classified_side: AggressorSide::Unknown,
                },
            ));
        }
        if stored.is_empty() {
            return Ok((FootprintUpdateKind::Historical, tip_bar));
        }
        for (replaced, trade) in stored {
            match replaced {
                Some(position) => self.trades[position] = trade,
                None => self.trades.push(trade),
            }
        }
        self.trades[first_changed..].sort_by_key(trade_order_key);
        self.next_input_order = next_input_order;
        for (index, trade) in self.trades.iter().enumerate().skip(first_changed) {
            if let Some(trade_id) = trade.event.trade_id {
                self.trade_ids.insert(trade_id, index);
            }
        }
        let first_bar = self.rebuild_from(first_changed);
        self.revision = self.revision.saturating_add(1);
        Ok((FootprintUpdateKind::Historical, first_bar))
    }

    /// Replace every retained print at or after the batch's earliest timestamp with the batch and
    /// keep everything older. Returns the first bar index whose derived state may have changed,
    /// or `None` for an empty batch, which covers no span. Prints sorting into sealed history are
    /// skipped, as for [`Self::update_trades`].
    pub(crate) fn replace_trades_from_window(
        &mut self,
        input: Vec<FootprintTrade>,
    ) -> Result<Option<usize>, FootprintError> {
        validate_trade_batch(self.options, &input)?;
        let Some(from) = input.iter().map(|trade| trade.timestamp_micros).min() else {
            return Ok(None);
        };
        let cut = self
            .trades
            .partition_point(|trade| trade.event.timestamp_micros < from);
        let mut next_input_order = self.next_input_order;
        let mut window = Vec::with_capacity(input.len());
        for event in input {
            let input_order = next_input_order;
            next_input_order = next_input_order.saturating_add(1);
            let key = (
                event.timestamp_micros,
                event.sequence.unwrap_or(u64::MAX),
                input_order,
            );
            if self.sealed_floor.is_some_and(|floor| key < floor) {
                self.work.skipped_sealed_trades += 1;
                continue;
            }
            window.push(StoredTrade {
                event,
                input_order,
                classified_side: AggressorSide::Unknown,
            });
        }
        self.trades.truncate(cut);
        self.trades.extend(window);
        self.trades[cut..].sort_by_key(trade_order_key);
        self.next_input_order = next_input_order;
        self.trade_ids.retain(|_, position| *position < cut);
        for (index, trade) in self.trades.iter().enumerate().skip(cut) {
            if let Some(trade_id) = trade.event.trade_id {
                self.trade_ids.insert(trade_id, index);
            }
        }
        let first_bar = self.rebuild_from(cut);
        self.revision = self.revision.saturating_add(1);
        Ok(Some(first_bar))
    }

    pub(crate) fn batch_is_tip(&self, input: &[FootprintTrade]) -> bool {
        let mut previous = self.trades.last().map(trade_order_key);
        for (index, event) in input.iter().enumerate() {
            if event
                .trade_id
                .is_some_and(|trade_id| self.trade_ids.contains_key(&trade_id))
            {
                return false;
            }
            let key = (
                event.timestamp_micros,
                event.sequence.unwrap_or(u64::MAX),
                self.next_input_order.saturating_add(index as u64),
            );
            if previous.is_some_and(|previous| previous > key) {
                return false;
            }
            previous = Some(key);
        }
        true
    }

    pub fn bar(&self, index: usize) -> Option<&FootprintBar> {
        self.bars().get(index)
    }

    /// Re-derive every raw bar from the retained tape; sealed history is final and kept.
    fn rebuild(&mut self) {
        self.bars.truncate(self.sealed_bars);
        self.replay_checkpoints.clear();
        self.last_trade_price = self.rebuild_seed.last_trade_price;
        self.last_classified_side = self.rebuild_seed.last_classified_side;
        self.active_session = self.rebuild_seed.active_session;
        self.session_delta = self.rebuild_seed.session_delta;
        self.reclassify_from(0);
    }

    /// Rebuild the derived bars after the trades from `first_changed` changed, restoring the
    /// newest replay checkpoint that precedes them. Returns the first bar index that was rebuilt.
    /// The result is identical to [`Self::rebuild`]; only the unchanged prefix is skipped.
    fn rebuild_from(&mut self, first_changed: usize) -> usize {
        let Some(checkpoint) = self
            .replay_checkpoints
            .iter()
            .rev()
            .find(|checkpoint| {
                checkpoint.trade_count <= first_changed && checkpoint.bars_len <= self.bars.len()
            })
            .cloned()
        else {
            self.rebuild();
            return self.sealed_bars;
        };
        self.replay_checkpoints
            .retain(|retained| retained.trade_count <= checkpoint.trade_count);
        self.restore_checkpoint(&checkpoint);
        self.reclassify_from(checkpoint.trade_count);
        checkpoint.bars_len.saturating_sub(1).max(self.sealed_bars)
    }

    fn restore_checkpoint(&mut self, checkpoint: &ReplayCheckpoint) {
        self.bars.truncate(checkpoint.bars_len);
        // A checkpoint at the seal boundary points at a sealed bar, which is already final.
        if checkpoint.bars_len > self.sealed_bars
            && let (Some(active), Some(current)) =
                (checkpoint.active_bar.clone(), self.bars.last_mut())
        {
            *current = active;
        }
        self.last_trade_price = checkpoint.last_trade_price;
        self.last_classified_side = checkpoint.last_classified_side;
        self.active_session = checkpoint.active_session;
        self.session_delta = checkpoint.session_delta;
    }

    /// Classify and aggregate the visible trades from `start` onto the current derived state.
    fn reclassify_from(&mut self, start: usize) {
        let trade_count = self.visible_trade_count();
        for index in start..trade_count {
            // The event has no heap-owned fields. Copying one value avoids retaining a second tape
            // while mutable derived state is rebuilt.
            let trade = self.trades[index].event.clone();
            let side = classify_aggressor(&trade, self.last_trade_price, self.last_classified_side);
            self.trades[index].classified_side = side;
            self.apply_classified_trade(&trade, side);
            self.maybe_record_replay_checkpoint(index + 1);
        }
        self.work.historical_rebuilds += 1;
        self.work.rebuilt_ticks += trade_count.saturating_sub(start);
    }

    fn maybe_record_replay_checkpoint(&mut self, trade_count: usize) {
        if trade_count == 0 || !trade_count.is_multiple_of(REPLAY_CHECKPOINT_INTERVAL) {
            return;
        }
        if self
            .replay_checkpoints
            .iter()
            .any(|checkpoint| checkpoint.trade_count == trade_count)
        {
            return;
        }
        if self.replay_checkpoints.len() == MAX_REPLAY_CHECKPOINTS {
            self.replay_checkpoints.remove(0);
        }
        self.replay_checkpoints.push(ReplayCheckpoint {
            trade_count,
            bars_len: self.bars.len(),
            active_bar: self.bars.last().cloned(),
            last_trade_price: self.last_trade_price,
            last_classified_side: self.last_classified_side,
            active_session: self.active_session,
            session_delta: self.session_delta,
        });
    }

    fn rebuild_visible_from_checkpoint(&mut self, visible_trades: usize) -> usize {
        let checkpoint = self
            .replay_checkpoints
            .iter()
            .rev()
            .find(|checkpoint| {
                checkpoint.trade_count <= visible_trades && checkpoint.bars_len <= self.bars.len()
            })
            .cloned();
        let start = if let Some(checkpoint) = checkpoint {
            self.restore_checkpoint(&checkpoint);
            checkpoint.trade_count
        } else {
            self.bars.truncate(self.sealed_bars);
            self.last_trade_price = self.rebuild_seed.last_trade_price;
            self.last_classified_side = self.rebuild_seed.last_classified_side;
            self.active_session = self.rebuild_seed.active_session;
            self.session_delta = self.rebuild_seed.session_delta;
            0
        };
        for index in start..visible_trades {
            let stored = self.trades[index].clone();
            self.apply_classified_trade(&stored.event, stored.classified_side);
            self.maybe_record_replay_checkpoint(index + 1);
        }
        let rebuilt_trades = visible_trades.saturating_sub(start);
        self.work.historical_rebuilds = self.work.historical_rebuilds.saturating_add(1);
        self.work.rebuilt_ticks = self.work.rebuilt_ticks.saturating_add(rebuilt_trades);
        rebuilt_trades
    }

    fn reindex_trade_ids(&mut self) {
        self.trade_ids.clear();
        self.trade_ids.reserve(
            self.trades
                .iter()
                .filter(|trade| trade.event.trade_id.is_some())
                .count(),
        );
        for (index, trade) in self.trades.iter().enumerate() {
            if let Some(trade_id) = trade.event.trade_id {
                self.trade_ids.insert(trade_id, index);
            }
        }
    }

    fn apply_classified_trade(&mut self, trade: &FootprintTrade, side: AggressorSide) {
        if self.active_session != Some(trade.session_id) {
            self.active_session = Some(trade.session_id);
            self.session_delta = 0.0;
        }
        self.last_trade_price = Some(trade.price);
        if side != AggressorSide::Unknown {
            self.last_classified_side = side;
        }
        let level = price_level(trade.price, self.options.tick_size);
        // The first raw trade always opens a bar: it did so when the bar before it was sealed.
        let start_new = self.bars.len() == self.sealed_bars
            || self
                .bars
                .last()
                .is_none_or(|bar| self.must_start_bar(bar, trade));
        if start_new {
            let start = match self.options.bars {
                FootprintBarAggregation::Time {
                    interval_micros,
                    anchor_micros,
                } => aligned_bucket_start(
                    trade.timestamp_micros,
                    interval_micros as i64,
                    anchor_micros,
                ),
                FootprintBarAggregation::Trades { .. }
                | FootprintBarAggregation::Volume { .. }
                | FootprintBarAggregation::Range { .. } => trade.timestamp_micros,
            };
            self.bars.push(FootprintBar {
                logical_index: self
                    .bars
                    .last()
                    .map_or(0, |bar| bar.logical_index.saturating_add(1)),
                start_timestamp_micros: start,
                end_timestamp_micros: trade.timestamp_micros,
                session_id: trade.session_id,
                open: trade.price,
                high: trade.price,
                low: trade.price,
                close: trade.price,
                bid_volume: 0.0,
                ask_volume: 0.0,
                unknown_volume: 0.0,
                total_volume: 0.0,
                delta: 0.0,
                delta_percent: 0.0,
                max_delta: 0.0,
                min_delta: 0.0,
                session_delta: self.session_delta,
                trade_count: 0,
                poc_level: level,
                poc_price: trade.price,
                levels: Vec::new(),
            });
        }
        let bar = self.bars.last_mut().expect("a trade always owns a bar");
        bar.end_timestamp_micros = trade.timestamp_micros;
        bar.high = bar.high.max(trade.price);
        bar.low = bar.low.min(trade.price);
        bar.close = trade.price;
        bar.trade_count = bar.trade_count.saturating_add(1);
        bar.total_volume += trade.volume;
        let delta = match side {
            AggressorSide::Buy => {
                bar.ask_volume += trade.volume;
                trade.volume
            }
            AggressorSide::Sell => {
                bar.bid_volume += trade.volume;
                -trade.volume
            }
            AggressorSide::Unknown => {
                bar.unknown_volume += trade.volume;
                0.0
            }
        };
        bar.delta += delta;
        bar.max_delta = bar.max_delta.max(bar.delta);
        bar.min_delta = bar.min_delta.min(bar.delta);
        self.session_delta += delta;
        bar.session_delta = self.session_delta;

        let level_position = bar
            .levels
            .binary_search_by_key(&level, |entry| entry.level)
            .unwrap_or_else(|position| {
                bar.levels.insert(
                    position,
                    FootprintLevel {
                        level,
                        price: level as f64 * self.options.tick_size,
                        ..FootprintLevel::default()
                    },
                );
                position
            });
        let cell = &mut bar.levels[level_position];
        cell.total_volume += trade.volume;
        match side {
            AggressorSide::Buy => cell.ask_volume += trade.volume,
            AggressorSide::Sell => cell.bid_volume += trade.volume,
            AggressorSide::Unknown => cell.unknown_volume += trade.volume,
        }
        cell.delta = cell.ask_volume - cell.bid_volume;
        recompute_bar_derived(bar, self.options.imbalance);
    }

    fn must_start_bar(&self, bar: &FootprintBar, trade: &FootprintTrade) -> bool {
        if bar.session_id != trade.session_id {
            return true;
        }
        match self.options.bars {
            FootprintBarAggregation::Time {
                interval_micros,
                anchor_micros,
            } => {
                aligned_bucket_start(
                    trade.timestamp_micros,
                    interval_micros as i64,
                    anchor_micros,
                ) != bar.start_timestamp_micros
            }
            FootprintBarAggregation::Trades { trades_per_bar } => bar.trade_count >= trades_per_bar,
            FootprintBarAggregation::Volume { volume_per_bar } => {
                bar.total_volume >= volume_per_bar
            }
            FootprintBarAggregation::Range { range_ticks } => {
                price_level(bar.high, self.options.tick_size)
                    .saturating_sub(price_level(bar.low, self.options.tick_size))
                    >= i64::from(range_ticks)
            }
        }
    }
}

impl ChartEngine {
    /// The series whose price-axis chrome (title, last value, countdown, price line and
    /// bid/ask) `series` shows. A footprint drawn for an order-flow presentation stands in for
    /// the presentation's primary price series, which the host keeps as whitespace, so it shows
    /// the primary's chrome: the host's price-axis toggles, symbol title and quotes keep
    /// applying when the chart type changes to or from the footprint.
    pub(crate) fn price_chrome_source<'a>(&'a self, series: &'a SeriesEntry) -> &'a SeriesEntry {
        let Some(stream) = series.footprint.as_ref().map(|state| state.trade_stream_id) else {
            return series;
        };
        self.order_flow_tapes
            .iter()
            .find(|&&(_, tape)| tape == stream)
            .and_then(|&(primary, _)| self.series_entry(primary))
            .filter(|primary| primary.id != series.id && primary.pane_index == series.pane_index)
            .unwrap_or(series)
    }

    pub fn replay_clock_micros(&self) -> Option<i64> {
        self.replay_clock_micros
    }

    pub(crate) fn replay_cutoff_seconds(&self) -> Option<i64> {
        self.replay_clock_micros
            .map(|clock| clock.div_euclid(MICROS_PER_SECOND))
    }

    pub(crate) fn replay_time_is_visible(&self, time: i64) -> bool {
        self.replay_cutoff_seconds()
            .is_none_or(|cutoff| time <= cutoff)
    }

    /// Apply one host clock to the chart's ordinary time-domain rows and every canonical trade
    /// stream. Source rows and future trades stay retained; only the visible projections change.
    pub fn set_replay_clock_micros(
        &mut self,
        clock_micros: Option<i64>,
    ) -> Result<ReplayClockStats, FootprintError> {
        if clock_micros
            .is_some_and(|clock| !(MIN_TIMESTAMP_MICROS..=MAX_TIMESTAMP_MICROS).contains(&clock))
        {
            return Err(FootprintError::InvalidTimestamp { index: 0 });
        }
        let previous_clock_micros = self.replay_clock_micros;
        if previous_clock_micros == clock_micros {
            return Ok(ReplayClockStats {
                previous_clock_micros,
                clock_micros,
                stream_count: self.trade_streams.len(),
                ..ReplayClockStats::default()
            });
        }

        let mut stream_ids = self.trade_streams.keys().copied().collect::<Vec<_>>();
        stream_ids.sort_unstable();
        let mut stats = ReplayClockStats {
            previous_clock_micros,
            clock_micros,
            stream_count: stream_ids.len(),
            ..ReplayClockStats::default()
        };
        for stream_id in &stream_ids {
            let seek = self
                .trade_streams
                .get_mut(stream_id)
                .expect("collected trade stream remains live")
                .set_replay_clock_micros(clock_micros)?;
            stats.visible_trades = stats.visible_trades.saturating_add(seek.visible_trades);
            stats.rebuilt_trades = stats.rebuilt_trades.saturating_add(seek.rebuilt_trades);
            stats.incremental_trades = stats
                .incremental_trades
                .saturating_add(seek.incremental_trades);
        }
        for stream_id in stream_ids {
            self.refresh_trade_bar_dependents_from(stream_id, None)?;
            self.refresh_footprint_series_from_stream(stream_id, None)?;
        }
        self.replay_clock_micros = clock_micros;
        self.refresh_synthetic_replay_projections()
            .map_err(|_| FootprintError::InvalidAggregation)?;
        let cutoff_seconds = self
            .sequence_points
            .is_none()
            .then(|| clock_micros.map(|clock| clock.div_euclid(MICROS_PER_SECOND)))
            .flatten();
        if self.data.set_time_cutoff(cutoff_seconds) {
            self.refresh_all_resampled_targets();
        }
        self.recompute_all_indicators();
        self.sync_time_points();
        self.invalidate_frame_scene();
        Ok(stats)
    }

    /// Create a bounded chart-level trade stream keyed by the host instrument identity. The
    /// stream owns canonical ordering, classification, corrections and retention; dependent
    /// footprint/study series refer to it by the returned opaque id.
    pub fn add_trade_stream(
        &mut self,
        key: &str,
        options: FootprintAggregationOptions,
    ) -> Result<u64, FootprintError> {
        if !matches!(options.bars, FootprintBarAggregation::Time { .. })
            && !self.synthetic_series.is_empty()
        {
            return Err(FootprintError::SequenceDomainInUse);
        }
        if key.is_empty() || key.len() > MAX_TRADE_STREAM_KEY_BYTES {
            return Err(FootprintError::InvalidTradeStreamKey);
        }
        if let Some(&stream_id) = self.trade_stream_keys.get(key) {
            let existing = self
                .trade_stream(stream_id)
                .ok_or(FootprintError::UnknownTradeStream(stream_id))?;
            if existing.options() != options {
                return Err(FootprintError::InvalidAggregation);
            }
            return Ok(stream_id);
        }
        if self.trade_streams.len() >= MAX_TRADE_STREAMS {
            return Err(FootprintError::TradeStreamCapacity);
        }
        let stream_id = self.next_trade_stream_id;
        self.next_trade_stream_id = self.next_trade_stream_id.saturating_add(1).max(1);
        self.trade_streams
            .insert(stream_id, FootprintAggregator::new(options)?);
        self.trade_stream_keys.insert(key.to_string(), stream_id);
        Ok(stream_id)
    }

    pub fn trade_stream_id(&self, key: &str) -> Option<u64> {
        self.trade_stream_keys.get(key).copied()
    }

    pub fn trade_stream_revision(&self, stream_id: u64) -> Option<u64> {
        self.trade_stream(stream_id)
            .map(FootprintAggregator::revision)
    }

    pub fn trade_stream_replay_clock_micros(&self, stream_id: u64) -> Option<Option<i64>> {
        Some(self.trade_stream(stream_id)?.replay_clock_micros())
    }

    pub fn set_trade_stream_replay_clock_micros(
        &mut self,
        stream_id: u64,
        clock_micros: Option<i64>,
    ) -> Result<ReplaySeekStats, FootprintError> {
        let stats = self
            .trade_streams
            .get_mut(&stream_id)
            .ok_or(FootprintError::UnknownTradeStream(stream_id))?
            .set_replay_clock_micros(clock_micros)?;
        if stats.previous_clock_micros != stats.clock_micros {
            self.invalidate_profile_drawings_using_stream(stream_id);
            self.refresh_trade_bar_dependents_from(stream_id, None)?;
            self.refresh_footprint_series_from_stream(stream_id, None)?;
        }
        Ok(stats)
    }

    pub fn trade_stream_stats(&self, stream_id: u64) -> Option<TradeStreamStats> {
        let stream = self.trade_stream(stream_id)?;
        let bar_dependents = self.trade_bar_dependents.get(&stream_id);
        Some(TradeStreamStats {
            revision: stream.revision(),
            stream_capacity_bytes: stream.capacity_bytes(),
            dependent_count: bar_dependents.map_or(0, Vec::len),
            dependent_rebuilds: bar_dependents
                .into_iter()
                .flatten()
                .map(|dependent| dependent.rebuilds)
                .sum::<u64>(),
            dependent_incremental_updates: bar_dependents
                .into_iter()
                .flatten()
                .map(|dependent| dependent.incremental_updates)
                .sum::<u64>(),
        })
    }

    /// Return a bounded, newest-first time-and-sales projection of the canonical classified tape.
    pub fn time_and_sales(
        &self,
        stream_id: u64,
        options: TimeAndSalesOptions,
    ) -> Result<Vec<TimeAndSalesRow>, FootprintError> {
        if !options.minimum_volume.is_finite()
            || options.minimum_volume < 0.0
            || options.max_rows > MAX_TIME_AND_SALES_ROWS
        {
            return Err(FootprintError::InvalidTimeAndSalesOptions);
        }
        let stream = self
            .trade_stream(stream_id)
            .ok_or(FootprintError::UnknownTradeStream(stream_id))?;
        Ok(stream.trades[..stream.visible_trade_count()]
            .iter()
            .rev()
            .filter(|stored| {
                stored.event.volume >= options.minimum_volume
                    && options
                        .side
                        .is_none_or(|side| side == stored.classified_side)
            })
            .take(options.max_rows)
            .map(|stored| TimeAndSalesRow {
                timestamp_micros: stored.event.timestamp_micros,
                price: stored.event.price,
                volume: stored.event.volume,
                aggressor: stored.classified_side,
                trade_id: stored.event.trade_id,
                conditions: stored.event.conditions,
            })
            .collect())
    }

    pub fn remove_trade_stream(&mut self, stream_id: u64) -> Result<(), FootprintError> {
        if !self.trade_streams.contains_key(&stream_id) {
            return Err(FootprintError::UnknownTradeStream(stream_id));
        }
        if self.profile_drawings_use_stream(stream_id)
            || self.series.iter().any(|series| {
                series
                    .footprint
                    .as_ref()
                    .is_some_and(|state| state.trade_stream_id == stream_id && !series.removed)
            })
            || self
                .trade_bar_dependents
                .get(&stream_id)
                .is_some_and(|dependents| !dependents.is_empty())
        {
            return Err(FootprintError::TradeStreamInUse(stream_id));
        }
        self.trade_streams.remove(&stream_id);
        self.trade_stream_keys.retain(|_, id| *id != stream_id);
        self.forget_order_flow_tape(stream_id);
        Ok(())
    }

    fn install_footprint_bars_projection(
        &mut self,
        id: SeriesId,
        aggregation: FootprintAggregationOptions,
        bars: &[FootprintBar],
    ) -> Result<(), FootprintError> {
        if matches!(aggregation.bars, FootprintBarAggregation::Time { .. }) {
            let (times, open, high, low, close) = projection_columns(bars)?;
            if self.install_footprint_projection(id, times, open, high, low, close) {
                Ok(())
            } else {
                Err(FootprintError::UnknownSeries(id))
            }
        } else {
            let (points, open, high, low, close) = sequence_projection_columns(bars);
            if self.install_footprint_sequence_projection(id, points, open, high, low, close) {
                Ok(())
            } else {
                Err(FootprintError::UnknownSeries(id))
            }
        }
    }

    /// Rebind a footprint series to a canonical chart stream. The stream's aggregation policy is
    /// authoritative; the visual options remain series-local.
    pub fn bind_footprint_series_to_stream(
        &mut self,
        id: SeriesId,
        stream_id: u64,
    ) -> Result<(), FootprintError> {
        self.validate_series_id(id).map_err(series_error)?;
        let stream = self
            .trade_stream(stream_id)
            .ok_or(FootprintError::UnknownTradeStream(stream_id))?;
        let aggregation = stream.options();
        let bars = stream.bars().to_vec();
        let visual = self
            .series_entry(id)
            .and_then(|series| series.footprint.as_ref())
            .map(|state| state.visual.clone())
            .ok_or(FootprintError::UnknownSeries(id))?;
        let previous_stream_id = self
            .series_entry(id)
            .and_then(|series| series.footprint.as_ref())
            .map(|state| state.trade_stream_id)
            .ok_or(FootprintError::UnknownSeries(id))?;
        let state = self
            .series_entry_mut(id)
            .and_then(|series| series.footprint.as_mut())
            .ok_or(FootprintError::UnknownSeries(id))?;
        state.trade_stream_id = stream_id;
        state.visual = visual;
        self.install_footprint_bars_projection(id, aggregation, &bars)?;
        self.invalidate_frame_series(id);
        if previous_stream_id != stream_id {
            self.prune_trade_stream_if_unused(previous_stream_id);
        }
        Ok(())
    }

    /// Present `source`'s OHLC rows as placeholder clusters wherever footprint `id` has no
    /// order-flow bar: the candle plus an empty row grid over the bar's range in the active cell
    /// mode, so history older than the trade tape stays structurally continuous. `source` must be
    /// a candlestick or OHLC bar series; it is usually the hidden primary series the footprint
    /// replaces. `None` detaches it. The link ends by itself when `source` is removed.
    pub fn set_footprint_history_series(
        &mut self,
        id: SeriesId,
        source: Option<SeriesId>,
    ) -> Result<(), FootprintError> {
        self.validate_series_id(id).map_err(series_error)?;
        if let Some(source) = source {
            self.validate_series_id(source).map_err(series_error)?;
            if source == id
                || !self.series_entry(source).is_some_and(|series| {
                    matches!(series.kind, SeriesKind::Candlestick | SeriesKind::Bar)
                })
            {
                return Err(FootprintError::UnsupportedTradeBarSeries(source));
            }
        }
        let state = self
            .series_entry_mut(id)
            .and_then(|series| series.footprint.as_mut())
            .ok_or(FootprintError::UnknownSeries(id))?;
        if state.history_series != source {
            state.history_series = source;
            self.invalidate_frame_series(id);
        }
        Ok(())
    }

    /// The live candlestick or OHLC bar series footprint `id` presents as placeholder history.
    pub fn footprint_history_series(&self, id: SeriesId) -> Option<SeriesId> {
        let source = self.series_entry(id)?.footprint.as_ref()?.history_series?;
        self.series_entry(source)
            .is_some_and(|series| matches!(series.kind, SeriesKind::Candlestick | SeriesKind::Bar))
            .then_some(source)
    }

    /// Bind an ordinary candlestick or OHLC bar presentation to the canonical bars derived from
    /// a chart-level trade stream. The series retains presentation options only; trade ordering,
    /// corrections, aggregation, and logical non-time bar identity remain stream-owned.
    pub fn bind_trade_bar_series_to_stream(
        &mut self,
        id: SeriesId,
        stream_id: u64,
    ) -> Result<(), FootprintError> {
        self.validate_series_id(id).map_err(series_error)?;
        if !self
            .series_entry(id)
            .is_some_and(|series| matches!(series.kind, SeriesKind::Candlestick | SeriesKind::Bar))
        {
            return Err(FootprintError::UnsupportedTradeBarSeries(id));
        }
        if self.series_max_points(id).is_some() {
            return Err(FootprintError::InvalidAggregation);
        }
        self.trade_stream(stream_id)
            .ok_or(FootprintError::UnknownTradeStream(stream_id))?;
        for dependents in self.trade_bar_dependents.values_mut() {
            dependents.retain(|dependent| dependent.series_id != id);
        }
        self.trade_bar_dependents
            .entry(stream_id)
            .or_default()
            .push(TradeBarDependent {
                series_id: id,
                applied_revision: 0,
                rebuilds: 0,
                incremental_updates: 0,
            });
        self.refresh_trade_bar_dependents_from(stream_id, None)
    }

    /// Create the complete series/pane graph for one shared order-flow stream.
    ///
    /// `ticks_per_row == 0` selects automatic rows: levels are kept at the instrument tick and
    /// merged into legible display rows for the current zoom. The footprint series owns the
    /// last-value label, price line, and countdown; the primary series only supplies the bar
    /// grid, so a host installs it as whitespace while the footprint is shown.
    ///
    /// Any failure rolls back every series, pane dependency, and stream created by this call.
    pub fn add_order_flow_presentation(
        &mut self,
        stream_key: &str,
        primary_series: SeriesId,
        mut options: OrderFlowPresentationOptions,
    ) -> Result<OrderFlowPresentation, FootprintError> {
        self.validate_series_id(primary_series)
            .map_err(series_error)?;
        if options.aggregation.ticks_per_row == 0 {
            options.aggregation.ticks_per_row = 1;
            options.visual.adaptive_rows = true;
        }
        validate_chart_projection(options.aggregation)?;
        validate_visual_options(&options.visual)?;

        let stream = self.add_trade_stream(stream_key, options.aggregation)?;
        let mut presentation = OrderFlowPresentation {
            trade_stream: stream,
            footprint_series: None,
            ticks_per_row: options.aggregation.ticks_per_row,
            primary_series,
        };
        let result = (|| {
            if options.show_footprint {
                let series = self.add_footprint_series(FootprintSeriesOptions {
                    aggregation: options.aggregation,
                    visual: options.visual,
                })?;
                self.bind_footprint_series_to_stream(series, stream)?;
                presentation.footprint_series = Some(series);
            }
            Ok(())
        })();
        if let Err(error) = result {
            self.remove_order_flow_presentation(presentation);
            return Err(error);
        }
        self.remember_order_flow_tape(primary_series, stream);
        Ok(presentation)
    }

    /// Bring an existing order-flow graph to `options` in place, keeping its stream and every
    /// bar of its history. Rows, imbalance rules, cell display, the shown series and the
    /// big-trades indicator change without replaying the tape. The tick size and bar
    /// aggregation define the stream, so changing either needs a new presentation.
    ///
    /// On error `presentation` still describes exactly the graph that exists.
    pub fn reconfigure_order_flow_presentation(
        &mut self,
        presentation: &mut OrderFlowPresentation,
        mut options: OrderFlowPresentationOptions,
    ) -> Result<(), FootprintError> {
        let stream_id = presentation.trade_stream;
        if options.aggregation.ticks_per_row == 0 {
            options.aggregation.ticks_per_row = 1;
            options.visual.adaptive_rows = true;
        }
        validate_chart_projection(options.aggregation)?;
        validate_visual_options(&options.visual)?;
        let current = self
            .trade_stream(stream_id)
            .ok_or(FootprintError::UnknownTradeStream(stream_id))?
            .options();
        if current.tick_size != options.aggregation.tick_size
            || current.bars != options.aggregation.bars
        {
            return Err(FootprintError::InvalidAggregation);
        }
        self.trade_streams
            .get_mut(&stream_id)
            .ok_or(FootprintError::UnknownTradeStream(stream_id))?
            .set_row_options(
                options.aggregation.ticks_per_row,
                options.aggregation.imbalance,
            )?;
        presentation.ticks_per_row = options.aggregation.ticks_per_row;

        match (presentation.footprint_series, options.show_footprint) {
            (Some(series), true) => {
                self.series_entry_mut(series)
                    .and_then(|entry| entry.footprint.as_mut())
                    .ok_or(FootprintError::UnknownSeries(series))?
                    .visual = options.visual;
                self.invalidate_frame_series(series);
            }
            (Some(series), false) => {
                self.remove_series(series);
                presentation.footprint_series = None;
            }
            (None, true) => {
                let series = self.add_footprint_series(FootprintSeriesOptions {
                    aggregation: options.aggregation,
                    visual: options.visual,
                })?;
                if let Err(error) = self.bind_footprint_series_to_stream(series, stream_id) {
                    self.remove_series(series);
                    return Err(error);
                }
                presentation.footprint_series = Some(series);
            }
            (None, false) => {}
        }

        Ok(())
    }

    /// Replace or append canonical tape data and atomically advance every dependent presentation.
    ///
    /// Appending accumulates the host's new suffix onto the retained tape, so bars built from
    /// trades the host has since evicted are kept. Past [`ORDER_FLOW_MAX_RETAINED_TRADES`] the
    /// oldest bars are sealed into history, which spans at most
    /// [`ORDER_FLOW_MAX_RETAINED_SESSIONS`] sessions and [`ORDER_FLOW_MAX_STREAM_BYTES`].
    /// Replacing the tape discards that history.
    pub fn update_order_flow_presentation(
        &mut self,
        presentation: OrderFlowPresentation,
        trades: Vec<FootprintTrade>,
        append: bool,
    ) -> Result<FootprintUpdateKind, FootprintError> {
        let update = if append {
            self.update_trade_stream_trades(presentation.trade_stream, trades)?
        } else {
            self.set_trade_stream_trades(presentation.trade_stream, trades)?;
            FootprintUpdateKind::Historical
        };
        self.enforce_order_flow_retention(presentation);
        Ok(update)
    }

    /// Install a host's rewritten bounded tape window without discarding older history.
    ///
    /// The window is authoritative only for the span it covers: every print at or after its
    /// earliest timestamp is replaced by the window, so corrections, cancellations, backfilled
    /// prints and a restarted tape take effect, while bars built before that span (including
    /// sealed history) are kept. An empty window covers nothing and changes nothing.
    pub fn replace_order_flow_window(
        &mut self,
        presentation: OrderFlowPresentation,
        trades: Vec<FootprintTrade>,
    ) -> Result<(), FootprintError> {
        let stream_id = presentation.trade_stream;
        let stream = self
            .trade_stream(stream_id)
            .ok_or(FootprintError::UnknownTradeStream(stream_id))?;
        let previous_bar_count = stream.bars().len();
        let Some(first_bar) = self
            .trade_streams
            .get_mut(&stream_id)
            .ok_or(FootprintError::UnknownTradeStream(stream_id))?
            .replace_trades_from_window(trades)?
        else {
            return Ok(());
        };
        // A suffix projection only upserts rows, so a window that removed bars re-projects all.
        let incremental_from = self
            .trade_stream(stream_id)
            .is_some_and(|stream| stream.bars().len() >= previous_bar_count)
            .then_some(first_bar);
        self.invalidate_profile_drawings_using_stream(stream_id);
        self.refresh_trade_bar_dependents_from(stream_id, incremental_from)?;
        self.refresh_footprint_series_from_stream(stream_id, incremental_from)?;
        self.enforce_order_flow_retention(presentation);
        Ok(())
    }

    /// Join an older tape page to the front of an order-flow history, typically one page of a
    /// host's backfill paged backward from the oldest retained trade. Prints at or after the
    /// start of the retained history are skipped. Every dependent is re-projected once.
    pub fn prepend_order_flow_history(
        &mut self,
        presentation: OrderFlowPresentation,
        trades: Vec<FootprintTrade>,
    ) -> Result<HistoryPrefixStats, FootprintError> {
        let stream_id = presentation.trade_stream;
        let mut stats = self
            .trade_streams
            .get_mut(&stream_id)
            .ok_or(FootprintError::UnknownTradeStream(stream_id))?
            .prepend_history(trades)?;
        if stats.accepted_trades > 0 {
            self.invalidate_profile_drawings_using_stream(stream_id);
            self.refresh_trade_bar_dependents_from(stream_id, None)?;
            self.refresh_footprint_series_from_stream(stream_id, None)?;
            self.enforce_order_flow_retention(presentation);
        }
        stats.history_full |= self
            .trade_stream(stream_id)
            .is_some_and(|stream| stream.history_truncated);
        Ok(stats)
    }

    /// Seal raw bars past the raw-tape ceiling, then evict sealed history past the session and
    /// memory budgets. Sealing changes no bar, so only eviction touches dependent rows.
    fn enforce_order_flow_retention(&mut self, presentation: OrderFlowPresentation) {
        let stream_id = presentation.trade_stream;
        let Some(seal) = self
            .trade_stream(stream_id)
            .map(|stream| stream.bars_to_seal(ORDER_FLOW_MAX_RETAINED_TRADES))
        else {
            return;
        };
        self.seal_trade_stream_bars(stream_id, seal);
        let Some(keep) = self.trade_stream(stream_id).and_then(|stream| {
            stream.bars_within_history_budget(
                ORDER_FLOW_MAX_RETAINED_SESSIONS,
                ORDER_FLOW_MAX_STREAM_BYTES,
            )
        }) else {
            return;
        };
        if let Some(footprint) = presentation.footprint_series {
            self.data.trim_front(footprint, keep);
        }
        self.trim_trade_stream_front(stream_id, keep);
        match presentation.footprint_series {
            Some(footprint) => self.recompute_indicators_for(footprint),
            None => self.sync_time_points(),
        }
    }

    /// Seal the oldest `count` raw bars of a stream.
    fn seal_trade_stream_bars(&mut self, stream_id: u64, count: usize) {
        if count == 0 {
            return;
        }
        let Some(stream) = self.trade_streams.get_mut(&stream_id) else {
            return;
        };
        if stream.seal_bars(count) == 0 {
            return;
        }
        self.invalidate_profile_drawings_using_stream(stream_id);
    }

    /// Tear down a complete order-flow graph and release its fixed aggregation stream.
    pub fn remove_order_flow_presentation(&mut self, presentation: OrderFlowPresentation) -> bool {
        let mut changed = presentation
            .footprint_series
            .is_some_and(|series| self.remove_series(series));
        if self.remove_trade_stream(presentation.trade_stream).is_ok() {
            changed = true;
        }
        changed
    }

    /// Open the footprint viewport: bars wide enough for `bid x ask` numbers, anchored at the
    /// real-time edge, with every footprint price scale back on autoscale so the clusters are in
    /// view. Hosts call it when the user enters footprint mode, never on rebuilds, so the user's
    /// own zoom survives tape gaps and settings changes.
    pub fn fit_footprint_viewport(&mut self) {
        let scales = self
            .series
            .iter()
            .filter(|series| !series.removed && series.kind == SeriesKind::Footprint)
            .map(|series| (series.pane_index, series.price_scale_target))
            .collect::<Vec<_>>();
        for (pane, target) in scales {
            self.set_price_scale_auto_scale_for(pane, target, true);
        }
        // A chart that has not been laid out yet has a zero-width time scale, which would clamp
        // the spacing to nothing. Seed it with the CSS width; the first layout narrows it by the
        // axis widths without changing the spacing.
        if self.time_scale.width() <= 0.0 {
            self.time_scale.set_width(self.css_width);
        }
        self.set_bar_spacing(FOOTPRINT_BAR_SPACING);
        self.scroll_to_real_time();
    }

    /// Add a first-class tick-driven footprint series. Time bars use the chart's UTC-second
    /// projection; trade-count, volume, and range bars use the chart-owned logical sequence axis
    /// with full-resolution open/close times retained in its sidecar.
    pub fn add_footprint_series(
        &mut self,
        options: FootprintSeriesOptions,
    ) -> Result<SeriesId, FootprintError> {
        let id = self.add_series(SeriesKind::Footprint);
        if let Err(error) = self.configure_footprint_series(id, options) {
            self.remove_series(id);
            return Err(error);
        }
        Ok(id)
    }

    pub fn configure_footprint_series(
        &mut self,
        id: SeriesId,
        options: FootprintSeriesOptions,
    ) -> Result<(), FootprintError> {
        validate_chart_projection(options.aggregation)?;
        validate_visual_options(&options.visual)?;
        self.validate_series_id(id).map_err(series_error)?;
        let aggregator = FootprintAggregator::new(options.aggregation)?;
        let stream_id = self
            .series_entry(id)
            .and_then(|series| series.footprint.as_ref())
            .map(|state| state.trade_stream_id)
            .unwrap_or_else(|| {
                let stream_id = self.next_trade_stream_id;
                self.next_trade_stream_id = self.next_trade_stream_id.saturating_add(1).max(1);
                stream_id
            });
        self.trade_streams.insert(stream_id, aggregator);
        let had_data = !self.data_layer().plot(id).is_empty();
        let series = self
            .series_entry_mut(id)
            .ok_or(FootprintError::UnknownSeries(id))?;
        series.kind = SeriesKind::Footprint;
        series.feature = None;
        let history_series = series
            .footprint
            .as_ref()
            .and_then(|state| state.history_series);
        series.footprint = Some(FootprintSeriesState {
            trade_stream_id: stream_id,
            visual: options.visual,
            history_series,
            row_merge: Default::default(),
        });
        series.price_format = footprint_price_format(options.aggregation.tick_size);
        series.custom_frame = Default::default();
        self.adopt_scale_price_format(id);
        self.data.set_rows_count_as_data(id, true);
        if had_data {
            let cleared = self.install_footprint_projection(
                id,
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            );
            debug_assert!(cleared);
        }
        self.invalidate_frame_series(id);
        Ok(())
    }

    pub fn footprint_series_options(&self, id: SeriesId) -> Option<FootprintSeriesOptions> {
        let state = self.series_entry(id)?.footprint.as_ref()?;
        Some(FootprintSeriesOptions {
            aggregation: self.trade_stream(state.trade_stream_id)?.options(),
            visual: state.visual.clone(),
        })
    }

    pub fn apply_footprint_series_options(
        &mut self,
        id: SeriesId,
        options: FootprintSeriesOptions,
    ) -> Result<(), FootprintError> {
        validate_chart_projection(options.aggregation)?;
        validate_visual_options(&options.visual)?;
        self.validate_series_id(id).map_err(series_error)?;
        let stream_id = self
            .series_entry(id)
            .and_then(|series| series.footprint.as_ref())
            .map(|state| state.trade_stream_id)
            .ok_or(FootprintError::UnknownSeries(id))?;
        let current = self
            .trade_stream(stream_id)
            .ok_or(FootprintError::UnknownSeries(id))?
            .options();
        if current.tick_size == options.aggregation.tick_size
            && current.bars == options.aggregation.bars
        {
            // Rows and imbalance rules re-derive in place from the per-tick levels, so the
            // stream's sealed history survives them.
            self.trade_streams
                .get_mut(&stream_id)
                .ok_or(FootprintError::UnknownSeries(id))?
                .set_row_options(
                    options.aggregation.ticks_per_row,
                    options.aggregation.imbalance,
                )?;
            self.series_entry_mut(id)
                .and_then(|series| series.footprint.as_mut())
                .expect("validated footprint series")
                .visual = options.visual;
            self.invalidate_frame_series(id);
            return Ok(());
        }
        let dependent_count = self
            .series
            .iter()
            .filter(|series| {
                !series.removed
                    && series
                        .footprint
                        .as_ref()
                        .is_some_and(|state| state.trade_stream_id == stream_id)
            })
            .count();
        if dependent_count > 1 {
            return Err(FootprintError::TradeStreamInUse(stream_id));
        }
        let trades = self
            .trade_stream(stream_id)
            .ok_or(FootprintError::UnknownSeries(id))?
            .trades()
            .cloned()
            .collect::<Vec<_>>();
        let mut aggregator = FootprintAggregator::new(options.aggregation)?;
        aggregator.set_trades(trades)?;
        let aggregation = aggregator.options();
        self.trade_streams.insert(stream_id, aggregator);
        let bars = self
            .trade_stream(stream_id)
            .ok_or(FootprintError::UnknownSeries(id))?
            .bars()
            .to_vec();
        let series = self
            .series_entry_mut(id)
            .expect("validated footprint series");
        let state = series
            .footprint
            .as_mut()
            .expect("validated footprint series");
        state.trade_stream_id = stream_id;
        state.visual = options.visual;
        series.price_format = footprint_price_format(options.aggregation.tick_size);
        self.adopt_scale_price_format(id);
        self.install_footprint_bars_projection(id, aggregation, &bars)?;
        self.invalidate_frame_series(id);
        Ok(())
    }

    /// Footprint bars with levels grouped into the configured `ticks_per_row` rows.
    pub fn footprint_bars(&self, id: SeriesId) -> Option<Vec<FootprintBar>> {
        let stream_id = self.series_entry(id)?.footprint.as_ref()?.trade_stream_id;
        let stream = self.trade_stream(stream_id)?;
        Some(
            stream
                .bars()
                .iter()
                .map(|bar| stream.presented_bar(bar).into_owned())
                .collect(),
        )
    }

    pub fn footprint_bar(&self, id: SeriesId, bar_index: usize) -> Option<FootprintBar> {
        let stream_id = self.series_entry(id)?.footprint.as_ref()?.trade_stream_id;
        let stream = self.trade_stream(stream_id)?;
        Some(stream.presented_bar(stream.bar(bar_index)?).into_owned())
    }

    pub fn footprint_work_stats(&self, id: SeriesId) -> Option<FootprintWorkStats> {
        Some(
            self.trade_stream(self.series_entry(id)?.footprint.as_ref()?.trade_stream_id)?
                .work_stats(),
        )
    }

    pub fn set_footprint_trades(
        &mut self,
        id: SeriesId,
        trades: Vec<FootprintTrade>,
    ) -> Result<(), FootprintError> {
        self.validate_series_id(id).map_err(series_error)?;
        let stream_id = self
            .series_entry(id)
            .and_then(|series| series.footprint.as_ref())
            .map(|state| state.trade_stream_id)
            .ok_or(FootprintError::UnknownSeries(id))?;
        self.set_trade_stream_trades(stream_id, trades)
    }

    /// Atomically replace the canonical tape owned by a chart-level trade stream and refresh all
    /// footprint, candle/bar, study, and marker dependents from the resulting bar sequence.
    pub fn set_trade_stream_trades(
        &mut self,
        stream_id: u64,
        trades: Vec<FootprintTrade>,
    ) -> Result<(), FootprintError> {
        let mut next = self
            .trade_stream(stream_id)
            .ok_or(FootprintError::UnknownTradeStream(stream_id))?
            .clone();
        next.set_trades(trades)?;
        self.trade_streams.insert(stream_id, next);
        self.invalidate_profile_drawings_using_stream(stream_id);
        self.refresh_trade_bar_dependents_from(stream_id, None)?;
        self.refresh_footprint_series_from_stream(stream_id, None)
    }

    pub fn update_footprint_trade(
        &mut self,
        id: SeriesId,
        trade: FootprintTrade,
    ) -> Result<FootprintUpdateKind, FootprintError> {
        self.update_footprint_trades(id, vec![trade])
    }

    /// Apply a live trade batch while synchronizing the shared time/scale projection once. A batch
    /// containing only tip events merges the active/recent bars in one data-layer operation;
    /// corrections or late events reconstruct once after the final canonical tape is known.
    pub fn update_footprint_trades(
        &mut self,
        id: SeriesId,
        trades: Vec<FootprintTrade>,
    ) -> Result<FootprintUpdateKind, FootprintError> {
        self.validate_series_id(id).map_err(series_error)?;
        if trades.is_empty() {
            return Ok(FootprintUpdateKind::Tip);
        }
        let stream_id = self
            .series_entry(id)
            .and_then(|series| series.footprint.as_ref())
            .map(|state| state.trade_stream_id)
            .ok_or(FootprintError::UnknownSeries(id))?;
        self.update_trade_stream_trades(stream_id, trades)
    }

    pub fn update_trade_stream_trade(
        &mut self,
        stream_id: u64,
        trade: FootprintTrade,
    ) -> Result<FootprintUpdateKind, FootprintError> {
        self.update_trade_stream_trades(stream_id, vec![trade])
    }

    /// Apply a live trade batch to the canonical stream once, then incrementally advance every
    /// dependent presentation from the same derived bars. Late events and corrections rebuild
    /// one candidate tape before any visible state is changed.
    pub fn update_trade_stream_trades(
        &mut self,
        stream_id: u64,
        trades: Vec<FootprintTrade>,
    ) -> Result<FootprintUpdateKind, FootprintError> {
        if trades.is_empty() {
            self.trade_stream(stream_id)
                .ok_or(FootprintError::UnknownTradeStream(stream_id))?;
            return Ok(FootprintUpdateKind::Tip);
        }
        let stream = self
            .trade_stream(stream_id)
            .ok_or(FootprintError::UnknownTradeStream(stream_id))?;
        let options = stream.options();
        let batch_changes_visible_state = stream
            .replay_clock_micros()
            .is_none_or(|clock| trades.iter().any(|trade| trade.timestamp_micros <= clock));
        validate_trade_batch(options, &trades)?;
        let historical = !stream.batch_is_tip(&trades);
        let previous_bar_count = stream.bars().len();
        if historical {
            // The batch is validated above, so the in-place merge cannot fail part-way.
            let (result, first_bar) = self
                .trade_streams
                .get_mut(&stream_id)
                .ok_or(FootprintError::UnknownTradeStream(stream_id))?
                .apply_trades(trades)?;
            debug_assert_eq!(result, FootprintUpdateKind::Historical);
            if !batch_changes_visible_state {
                return Ok(FootprintUpdateKind::Historical);
            }
            self.invalidate_profile_drawings_using_stream(stream_id);
            self.refresh_trade_bar_dependents_from(stream_id, Some(first_bar))?;
            self.refresh_footprint_series_from_stream(stream_id, Some(first_bar))?;
            return Ok(FootprintUpdateKind::Historical);
        }

        if matches!(options.bars, FootprintBarAggregation::Time { .. }) {
            validate_projection_sessions(stream.bars(), options, &trades)?;
        }
        let result = self
            .trade_streams
            .get_mut(&stream_id)
            .ok_or(FootprintError::UnknownTradeStream(stream_id))?
            .update_trades(trades)?;
        debug_assert_eq!(result, FootprintUpdateKind::Tip);
        if !batch_changes_visible_state {
            return Ok(result);
        }
        self.invalidate_profile_drawings_using_stream(stream_id);
        let from = previous_bar_count.saturating_sub(1);
        self.refresh_trade_bar_dependents_from(stream_id, Some(from))?;
        self.refresh_footprint_series_from_stream(stream_id, Some(from))?;
        Ok(result)
    }

    fn refresh_footprint_series_from_stream(
        &mut self,
        stream_id: u64,
        incremental_from: Option<usize>,
    ) -> Result<(), FootprintError> {
        let stream = self
            .trade_stream(stream_id)
            .ok_or(FootprintError::UnknownTradeStream(stream_id))?;
        let options = stream.options();
        let time_bars = matches!(options.bars, FootprintBarAggregation::Time { .. });
        let series_ids = self
            .series
            .iter()
            .filter(|series| !series.removed)
            .filter_map(|series| {
                series
                    .footprint
                    .as_ref()
                    .is_some_and(|state| state.trade_stream_id == stream_id)
                    .then_some(series.id)
            })
            .collect::<Vec<_>>();
        // Time bars are keyed by timestamp, so retention trimming the front cannot misalign an
        // appended suffix. Non-time bars share a logical sequence sidecar whose prefix a
        // series-local retention cap can evict, so they keep the full projection path.
        let incremental_for =
            |engine: &Self, id: SeriesId| time_bars || engine.series_max_points(id).is_none();
        // Snapshot before any install: a capped series trims the shared stream as it installs.
        let bars = stream.bars();
        let from = incremental_from.map(|from| from.min(bars.len()));
        let suffix = from.map(|from| bars[from..].to_vec());
        let full = (from.is_none() || series_ids.iter().any(|id| !incremental_for(self, *id)))
            .then(|| bars.to_vec());
        for id in series_ids {
            let incrementally_installed = match (from, &suffix) {
                (Some(from), Some(suffix)) if incremental_for(self, id) => {
                    if time_bars {
                        let (times, open, high, low, close) = projection_columns(suffix)?;
                        self.update_footprint_projection_bars(id, times, open, high, low, close) > 0
                    } else {
                        let projection = sequence_projection_columns(suffix);
                        self.update_footprint_sequence_projection_bars(id, from, projection) > 0
                    }
                }
                _ => false,
            };
            if !incrementally_installed {
                // A rejected suffix falls back to the stream's current canonical bars.
                let current;
                let bars = match &full {
                    Some(bars) => bars.as_slice(),
                    None => {
                        current = self
                            .trade_stream(stream_id)
                            .ok_or(FootprintError::UnknownTradeStream(stream_id))?
                            .bars()
                            .to_vec();
                        current.as_slice()
                    }
                };
                self.install_footprint_bars_projection(id, options, bars)?;
            }
            self.invalidate_frame_series(id);
        }
        Ok(())
    }

    pub(crate) fn footprint_capacity_bytes(&self) -> usize {
        self.series
            .iter()
            .filter_map(|series| series.footprint.as_ref())
            .filter_map(|state| self.trade_stream(state.trade_stream_id))
            .map(FootprintAggregator::capacity_bytes)
            .sum()
    }

    pub(crate) fn trim_footprint_rows_front(&mut self, id: SeriesId, keep: usize) {
        if let Some(stream_id) = self
            .series_entry(id)
            .and_then(|series| series.footprint.as_ref())
            .map(|state| state.trade_stream_id)
        {
            self.trim_trade_stream_front(stream_id, keep);
        }
    }

    /// Keep a trade stream's newest `keep` visible bars and trim every bound dependent to the
    /// same bar boundary. Raw bars inside the evicted range are sealed first. Footprint series
    /// rows are trimmed by their caller.
    fn trim_trade_stream_front(&mut self, stream_id: u64, keep: usize) {
        let Some(stream) = self.trade_stream(stream_id) else {
            return;
        };
        let total = stream.bars.len();
        let evict = total.saturating_sub(keep.saturating_add(stream.hidden_bar_count()));
        if evict == 0 {
            return;
        }
        let unsealed = evict.saturating_sub(stream.sealed_bars);
        self.seal_trade_stream_bars(stream_id, unsealed);
        if let Some(stream) = self.trade_streams.get_mut(&stream_id) {
            stream.evict_sealed_bars(evict);
        }
        if let Some(dependents) = self.trade_bar_dependents.get(&stream_id).cloned() {
            for dependent in dependents {
                self.data.trim_front(dependent.series_id, keep);
            }
        }
        let sequence_owner = self.trade_stream(stream_id).is_some_and(|stream| {
            !matches!(stream.options().bars, FootprintBarAggregation::Time { .. })
        });
        if sequence_owner && let Some(points) = self.sequence_points.as_mut() {
            if points.len() > keep {
                points.drain(..points.len() - keep);
            }
            for (index, point) in points.iter_mut().enumerate() {
                point.logical_index = index as u64;
            }
            self.sync_sequence_axis_times();
        }
    }

    fn trade_stream_bars(&self, stream_id: u64) -> Result<&[FootprintBar], FootprintError> {
        self.trade_stream(stream_id)
            .map(FootprintAggregator::bars)
            .ok_or(FootprintError::UnknownTradeStream(stream_id))
    }

    /// Read-only view of a chart trade stream: its raw tape, bars and retained history.
    pub fn trade_stream(&self, stream_id: u64) -> Option<&FootprintAggregator> {
        self.trade_streams.get(&stream_id)
    }

    pub(crate) fn is_trade_bar_dependent(&self, series_id: SeriesId) -> bool {
        self.trade_bar_dependents
            .values()
            .flatten()
            .any(|dependent| dependent.series_id == series_id)
    }

    pub(crate) fn prune_trade_stream_if_unused(&mut self, stream_id: u64) {
        let used = self.series.iter().any(|series| {
            !series.removed
                && series
                    .footprint
                    .as_ref()
                    .is_some_and(|state| state.trade_stream_id == stream_id)
        }) || self.trade_stream_keys.values().any(|&id| id == stream_id)
            || self
                .trade_bar_dependents
                .get(&stream_id)
                .is_some_and(|dependents| !dependents.is_empty());
        if !used {
            self.trade_streams.remove(&stream_id);
        }
    }

    fn refresh_trade_bar_dependents_from(
        &mut self,
        stream_id: u64,
        incremental_from: Option<usize>,
    ) -> Result<(), FootprintError> {
        let stream = self
            .trade_stream(stream_id)
            .ok_or(FootprintError::UnknownTradeStream(stream_id))?;
        let aggregation = stream.options();
        let revision = stream.revision();
        let time_bars = matches!(aggregation.bars, FootprintBarAggregation::Time { .. });
        let dependents = self
            .trade_bar_dependents
            .get(&stream_id)
            .cloned()
            .unwrap_or_default();
        // Candle/bar dependents never trim the stream, so each pass projects owned columns from
        // the borrowed bars instead of copying the whole footprint history per update.
        for dependent in &dependents {
            let incrementally_installed = if let Some(from) = incremental_from {
                let bars = self.trade_stream_bars(stream_id)?;
                let from = from.min(bars.len());
                if time_bars {
                    let (times, open, high, low, close) = projection_columns(&bars[from..])?;
                    self.update_series_bars_sanitized(
                        dependent.series_id,
                        times,
                        open,
                        high,
                        low,
                        close,
                    ) > 0
                } else {
                    let projection = sequence_projection_columns(&bars[from..]);
                    self.update_trade_bar_sequence_projection_bars(
                        dependent.series_id,
                        from,
                        projection,
                    ) > 0
                }
            } else {
                false
            };
            if !incrementally_installed {
                let bars = self.trade_stream_bars(stream_id)?;
                let installed = if time_bars {
                    let (times, open, high, low, close) = projection_columns(bars)?;
                    self.install_series_data(dependent.series_id, times, open, high, low, close)
                } else {
                    let (points, open, high, low, close) = sequence_projection_columns(bars);
                    self.install_trade_bar_sequence_projection(
                        dependent.series_id,
                        points,
                        open,
                        high,
                        low,
                        close,
                    )
                };
                if !installed {
                    return Err(FootprintError::UnknownSeries(dependent.series_id));
                }
            }
        }
        if let Some(dependents) = self.trade_bar_dependents.get_mut(&stream_id) {
            for dependent in dependents {
                if dependent.applied_revision != revision {
                    dependent.applied_revision = revision;
                    if incremental_from.is_some() {
                        dependent.incremental_updates =
                            dependent.incremental_updates.saturating_add(1);
                    } else {
                        dependent.rebuilds = dependent.rebuilds.saturating_add(1);
                    }
                }
            }
        }
        Ok(())
    }
}

const MAXIMUM_ROW_MERGE: u32 = 1_000_000_000;

/// Smallest 1-2-5 multiple of the stored row that is at least `minimum_px` tall when one stored
/// row is `row_px` tall.
#[must_use]
pub fn footprint_row_merge(row_px: f64, minimum_px: f64) -> u32 {
    if !row_px.is_finite() || row_px <= 0.0 || row_px >= minimum_px {
        return 1;
    }
    let wanted = minimum_px / row_px;
    let mut decade = 1_u32;
    while decade <= MAXIMUM_ROW_MERGE / 5 {
        for step in [1, 2, 5] {
            let candidate = decade * step;
            if f64::from(candidate) >= wanted {
                return candidate;
            }
        }
        decade *= 10;
    }
    MAXIMUM_ROW_MERGE
}

/// Extra CSS px a finer display row must clear above the legibility minimum before automatic
/// rows step down to it. Coarser steps happen as soon as the current row falls below the
/// minimum, so the band between the two thresholds keeps a scale hovering near a 1-2-5 boundary
/// from flipping the row size on every tick.
pub(crate) const ROW_MERGE_DEADBAND_PX: f64 = 2.0;

/// The display-row merge remembered between frames, valid only for the legibility minimum and
/// stored row size it was chosen for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RowMergeMemory {
    pub merge: u32,
    pub minimum_px: f64,
    pub stored_row_size: f64,
}

/// [`footprint_row_merge`] with hysteresis against `current`, the merge shown last frame:
/// - A row shorter than `minimum_px` steps coarser immediately.
/// - A finer row is taken only once it is at least `minimum_px + ROW_MERGE_DEADBAND_PX` tall.
/// - Otherwise the current merge stays, so an unchanged scale never re-buckets rows.
#[must_use]
pub(crate) fn settled_footprint_row_merge(row_px: f64, minimum_px: f64, current: u32) -> u32 {
    let fresh = footprint_row_merge(row_px, minimum_px);
    if current == 0 || !row_px.is_finite() || row_px <= 0.0 {
        return fresh;
    }
    if row_px * f64::from(current) < minimum_px {
        return fresh;
    }
    footprint_row_merge(row_px, minimum_px + ROW_MERGE_DEADBAND_PX).min(current)
}

/// One bar's levels regrouped into rows of `merge` stored rows, with imbalances, stacks, and POC
/// recomputed on the display rows so every highlight describes what is drawn.
pub(crate) fn merged_footprint_bar(
    bar: &FootprintBar,
    merge: u32,
    imbalance: FootprintImbalanceOptions,
    display_row_size: f64,
) -> FootprintBar {
    let merge = i64::from(merge.max(1));
    let mut levels: Vec<FootprintLevel> = Vec::new();
    for level in &bar.levels {
        let row = level.level.div_euclid(merge);
        match levels.last_mut() {
            Some(last) if last.level == row => {
                last.bid_volume += level.bid_volume;
                last.ask_volume += level.ask_volume;
                last.unknown_volume += level.unknown_volume;
                last.total_volume += level.total_volume;
                last.delta += level.delta;
            }
            _ => levels.push(FootprintLevel {
                level: row,
                price: row as f64 * display_row_size,
                bid_volume: level.bid_volume,
                ask_volume: level.ask_volume,
                unknown_volume: level.unknown_volume,
                total_volume: level.total_volume,
                delta: level.delta,
                ..FootprintLevel::default()
            }),
        }
    }
    let mut merged = FootprintBar {
        levels,
        ..bar.clone_without_levels()
    };
    recompute_bar_derived(&mut merged, imbalance);
    merged
}

/// The POC price [`merged_footprint_bar`] computes for the same rows, without building them.
pub(crate) fn merged_poc_price(bar: &FootprintBar, merge: u32, display_row_size: f64) -> f64 {
    let merge = i64::from(merge.max(1));
    if merge == 1 {
        return bar.poc_price;
    }
    let distance = |row: i64| (row as f64 * display_row_size - bar.close).abs();
    bar.levels
        .chunk_by(|left, right| left.level.div_euclid(merge) == right.level.div_euclid(merge))
        .map(|levels| {
            let total = levels
                .iter()
                .fold(0.0, |sum, level| sum + level.total_volume);
            (levels[0].level.div_euclid(merge), total)
        })
        .max_by(|(left_row, left_total), (right_row, right_total)| {
            left_total
                .total_cmp(right_total)
                .then_with(|| distance(*right_row).total_cmp(&distance(*left_row)))
                .then_with(|| right_row.cmp(left_row))
        })
        .map_or(bar.poc_price, |(row, _)| row as f64 * display_row_size)
}

/// One bar built from the trades of `earlier` followed by those of `later`, exactly as if they
/// had been aggregated together. The delta path continues from `earlier`'s close, and the
/// closing session delta is `later`'s, which already includes `earlier`.
fn joined_footprint_bar(
    earlier: &FootprintBar,
    later: &FootprintBar,
    imbalance: FootprintImbalanceOptions,
) -> FootprintBar {
    let mut levels = Vec::with_capacity(earlier.levels.len() + later.levels.len());
    let (mut left, mut right) = (
        earlier.levels.iter().peekable(),
        later.levels.iter().peekable(),
    );
    loop {
        let next = match (left.peek().copied(), right.peek().copied()) {
            (Some(a), Some(b)) if a.level == b.level => {
                left.next();
                right.next();
                FootprintLevel {
                    bid_volume: a.bid_volume + b.bid_volume,
                    ask_volume: a.ask_volume + b.ask_volume,
                    unknown_volume: a.unknown_volume + b.unknown_volume,
                    total_volume: a.total_volume + b.total_volume,
                    ..*a
                }
            }
            (Some(a), Some(b)) if a.level < b.level => {
                left.next();
                *a
            }
            (Some(a), None) => {
                left.next();
                *a
            }
            (_, Some(b)) => {
                right.next();
                *b
            }
            (None, None) => break,
        };
        levels.push(FootprintLevel {
            delta: next.ask_volume - next.bid_volume,
            ..next
        });
    }
    let mut joined = FootprintBar {
        start_timestamp_micros: earlier.start_timestamp_micros,
        open: earlier.open,
        high: earlier.high.max(later.high),
        low: earlier.low.min(later.low),
        bid_volume: earlier.bid_volume + later.bid_volume,
        ask_volume: earlier.ask_volume + later.ask_volume,
        unknown_volume: earlier.unknown_volume + later.unknown_volume,
        total_volume: earlier.total_volume + later.total_volume,
        delta: earlier.delta + later.delta,
        max_delta: earlier.max_delta.max(earlier.delta + later.max_delta),
        min_delta: earlier.min_delta.min(earlier.delta + later.min_delta),
        trade_count: earlier.trade_count.saturating_add(later.trade_count),
        levels,
        ..later.clone_without_levels()
    };
    recompute_bar_derived(&mut joined, imbalance);
    joined
}

fn validate_chart_projection(options: FootprintAggregationOptions) -> Result<(), FootprintError> {
    match options.bars {
        FootprintBarAggregation::Time {
            interval_micros,
            anchor_micros,
        } if interval_micros >= MICROS_PER_SECOND as u64
            && interval_micros.is_multiple_of(MICROS_PER_SECOND as u64)
            && anchor_micros % MICROS_PER_SECOND == 0 =>
        {
            Ok(())
        }
        FootprintBarAggregation::Trades { trades_per_bar } => (trades_per_bar > 0)
            .then_some(())
            .ok_or(FootprintError::UnsupportedChartAggregation),
        FootprintBarAggregation::Volume { volume_per_bar } => (volume_per_bar.is_finite()
            && volume_per_bar > 0.0)
            .then_some(())
            .ok_or(FootprintError::UnsupportedChartAggregation),
        FootprintBarAggregation::Range { range_ticks } => (range_ticks > 0)
            .then_some(())
            .ok_or(FootprintError::UnsupportedChartAggregation),
        FootprintBarAggregation::Time { .. } => Err(FootprintError::UnsupportedChartAggregation),
    }
}

fn validate_projection_sessions(
    bars: &[FootprintBar],
    options: FootprintAggregationOptions,
    trades: &[FootprintTrade],
) -> Result<(), FootprintError> {
    let FootprintBarAggregation::Time {
        interval_micros,
        anchor_micros,
    } = options.bars
    else {
        return Err(FootprintError::UnsupportedChartAggregation);
    };
    let mut sessions = HashMap::<i64, Option<u64>>::with_capacity(trades.len());
    for trade in trades {
        let bucket = aligned_bucket_start(
            trade.timestamp_micros,
            interval_micros as i64,
            anchor_micros,
        );
        if let Ok(index) = bars.binary_search_by_key(&bucket, |bar| bar.start_timestamp_micros)
            && bars[index].session_id != trade.session_id
        {
            return Err(FootprintError::ProjectionTimeCollision);
        }
        if let Some(previous) = sessions.insert(bucket, trade.session_id)
            && previous != trade.session_id
        {
            return Err(FootprintError::ProjectionTimeCollision);
        }
    }
    Ok(())
}

fn validate_visual_options(options: &FootprintVisualOptions) -> Result<(), FootprintError> {
    let within = |value: f64, range: core::ops::RangeInclusive<f64>| range.contains(&value);
    let weights = 100..=900;
    let valid = within(options.font_size, 6.0..=48.0)
        && within(options.histogram_opacity, 0.0..=1.0)
        && within(options.imbalance_opacity, 0.0..=1.0)
        && within(options.poc_width, 1.0..=4.0)
        && weights.contains(&options.text_weight)
        && weights.contains(&options.strong_text_weight)
        && options
            .font_family
            .as_deref()
            .is_none_or(|family| !family.trim().is_empty());
    if valid {
        Ok(())
    } else {
        Err(FootprintError::InvalidVisualOptions)
    }
}

fn footprint_price_format(tick_size: f64) -> SeriesPriceFormat {
    let precision = (0..=15)
        .find(|precision| {
            let scaled = tick_size * 10_f64.powi(*precision as i32);
            (scaled - scaled.round()).abs() <= scaled.abs().max(1.0) * 1e-10
        })
        .unwrap_or(15);
    SeriesPriceFormat {
        kind: PriceFormatKind::Price,
        precision,
        min_move: tick_size,
        formatter: None,
    }
}

/// Price extent of the rows containing `low` and `high`, padded half a tick so the lowest
/// and highest ticks sit inside their rows.
pub(crate) fn footprint_row_price_bounds(
    options: &FootprintAggregationOptions,
    low: f64,
    high: f64,
) -> (f64, f64) {
    let row_size = options.row_size();
    let half_tick = options.tick_size / 2.0;
    (
        options.row_level(low) as f64 * row_size - half_tick,
        options.row_level(high) as f64 * row_size + row_size - half_tick,
    )
}

fn series_error(error: SeriesIdError) -> FootprintError {
    match error {
        SeriesIdError::Unknown(id) => FootprintError::UnknownSeries(id),
        SeriesIdError::Stale(id) => FootprintError::StaleSeries(id),
    }
}

type ProjectionColumns = (Vec<i64>, Vec<f64>, Vec<f64>, Vec<f64>, Vec<f64>);
type SequenceProjectionColumns = (
    Vec<BarSequencePoint>,
    Vec<f64>,
    Vec<f64>,
    Vec<f64>,
    Vec<f64>,
);

fn projection_columns(bars: &[FootprintBar]) -> Result<ProjectionColumns, FootprintError> {
    let mut times = Vec::with_capacity(bars.len());
    let mut open = Vec::with_capacity(bars.len());
    let mut high = Vec::with_capacity(bars.len());
    let mut low = Vec::with_capacity(bars.len());
    let mut close = Vec::with_capacity(bars.len());
    for bar in bars {
        let time = bar.start_timestamp_micros.div_euclid(MICROS_PER_SECOND);
        if times.last() == Some(&time) {
            return Err(FootprintError::ProjectionTimeCollision);
        }
        times.push(time);
        open.push(bar.open);
        high.push(bar.high);
        low.push(bar.low);
        close.push(bar.close);
    }
    Ok((times, open, high, low, close))
}

fn sequence_projection_columns(bars: &[FootprintBar]) -> SequenceProjectionColumns {
    let mut points = Vec::with_capacity(bars.len());
    let mut open = Vec::with_capacity(bars.len());
    let mut high = Vec::with_capacity(bars.len());
    let mut low = Vec::with_capacity(bars.len());
    let mut close = Vec::with_capacity(bars.len());
    for bar in bars {
        points.push(BarSequencePoint {
            logical_index: bar.logical_index,
            open_timestamp_micros: bar.start_timestamp_micros,
            close_timestamp_micros: bar.end_timestamp_micros,
        });
        open.push(bar.open);
        high.push(bar.high);
        low.push(bar.low);
        close.push(bar.close);
    }
    (points, open, high, low, close)
}

fn validate_options(options: FootprintAggregationOptions) -> Result<(), FootprintError> {
    if !options.tick_size.is_finite() || options.tick_size <= 0.0 {
        return Err(FootprintError::InvalidTickSize);
    }
    if options.ticks_per_row == 0 || !options.row_size().is_finite() {
        return Err(FootprintError::InvalidAggregation);
    }
    let valid_bars = match options.bars {
        FootprintBarAggregation::Time {
            interval_micros,
            anchor_micros,
        } => {
            let timestamp_span = (MAX_TIMESTAMP_MICROS - MIN_TIMESTAMP_MICROS) as u64;
            interval_micros > 0
                && interval_micros <= timestamp_span
                && (MIN_TIMESTAMP_MICROS..=MAX_TIMESTAMP_MICROS).contains(&anchor_micros)
        }
        FootprintBarAggregation::Trades { trades_per_bar } => trades_per_bar > 0,
        FootprintBarAggregation::Volume { volume_per_bar } => {
            volume_per_bar.is_finite() && volume_per_bar > 0.0
        }
        FootprintBarAggregation::Range { range_ticks } => range_ticks > 0,
    };
    if !valid_bars {
        return Err(FootprintError::InvalidAggregation);
    }
    let imbalance = options.imbalance;
    if !imbalance.ratio.is_finite()
        || imbalance.ratio < 1.0
        || !imbalance.minimum_volume.is_finite()
        || imbalance.minimum_volume < 0.0
        || imbalance.consecutive_levels == 0
    {
        return Err(FootprintError::InvalidImbalance);
    }
    Ok(())
}

fn validate_trade_batch(
    options: FootprintAggregationOptions,
    input: &[FootprintTrade],
) -> Result<(), FootprintError> {
    validate_options(options)?;
    let mut ids = HashMap::with_capacity(input.len());
    for (index, trade) in input.iter().enumerate() {
        validate_trade(options, trade, index)?;
        if let Some(trade_id) = trade.trade_id
            && ids.insert(trade_id, index).is_some()
        {
            return Err(FootprintError::DuplicateTradeId { trade_id });
        }
    }
    Ok(())
}

fn validate_trade(
    options: FootprintAggregationOptions,
    trade: &FootprintTrade,
    index: usize,
) -> Result<(), FootprintError> {
    if !(MIN_TIMESTAMP_MICROS..=MAX_TIMESTAMP_MICROS).contains(&trade.timestamp_micros) {
        return Err(FootprintError::InvalidTimestamp { index });
    }
    if !trade.price.is_finite() || !(MIN_SAFE_VALUE..=MAX_SAFE_VALUE).contains(&trade.price) {
        return Err(FootprintError::InvalidPrice { index });
    }
    let scaled_price = trade.price / options.tick_size;
    if !scaled_price.is_finite() || scaled_price < i64::MIN as f64 || scaled_price > i64::MAX as f64
    {
        return Err(FootprintError::InvalidPrice { index });
    }
    let level = price_level(trade.price, options.tick_size);
    let snapped = level as f64 * options.tick_size;
    let tolerance =
        options.tick_size.abs() * 1e-9 + f64::EPSILON * trade.price.abs().max(1.0) * 4.0;
    if (snapped - trade.price).abs() > tolerance {
        return Err(FootprintError::OffGridPrice { index });
    }
    if !trade.volume.is_finite() || trade.volume <= 0.0 || trade.volume > MAX_SAFE_VALUE {
        return Err(FootprintError::InvalidVolume { index });
    }
    if trade.bid.is_some_and(|price| {
        !price.is_finite() || !(MIN_SAFE_VALUE..=MAX_SAFE_VALUE).contains(&price)
    }) || trade.ask.is_some_and(|price| {
        !price.is_finite() || !(MIN_SAFE_VALUE..=MAX_SAFE_VALUE).contains(&price)
    }) || matches!((trade.bid, trade.ask), (Some(bid), Some(ask)) if bid > ask)
    {
        return Err(FootprintError::InvalidQuote { index });
    }
    Ok(())
}

fn trade_order_key(trade: &StoredTrade) -> (i64, u64, u64) {
    (
        trade.event.timestamp_micros,
        trade.event.sequence.unwrap_or(u64::MAX),
        trade.input_order,
    )
}

fn classify_aggressor(
    trade: &FootprintTrade,
    previous_price: Option<f64>,
    previous_side: AggressorSide,
) -> AggressorSide {
    if trade.aggressor != AggressorSide::Unknown {
        return trade.aggressor;
    }
    if trade.ask.is_some_and(|ask| trade.price >= ask) {
        return AggressorSide::Buy;
    }
    if trade.bid.is_some_and(|bid| trade.price <= bid) {
        return AggressorSide::Sell;
    }
    match previous_price.and_then(|previous| trade.price.partial_cmp(&previous)) {
        Some(core::cmp::Ordering::Greater) => AggressorSide::Buy,
        Some(core::cmp::Ordering::Less) => AggressorSide::Sell,
        Some(core::cmp::Ordering::Equal) => previous_side,
        None => AggressorSide::Unknown,
    }
}

fn price_level(price: f64, tick_size: f64) -> i64 {
    (price / tick_size).round() as i64
}

fn aligned_bucket_start(timestamp: i64, interval: i64, anchor: i64) -> i64 {
    anchor + (timestamp - anchor).div_euclid(interval) * interval
}

/// Grow a replay boundary probe by one print: exactly the fields bar-start rules read.
fn replay_probe_add(bar: &mut FootprintBar, trade: &FootprintTrade) {
    bar.high = bar.high.max(trade.price);
    bar.low = bar.low.min(trade.price);
    bar.total_volume += trade.volume;
    bar.trade_count = bar.trade_count.saturating_add(1);
}

fn recompute_bar_derived(bar: &mut FootprintBar, options: FootprintImbalanceOptions) {
    bar.delta_percent = if bar.total_volume > 0.0 {
        bar.delta / bar.total_volume * 100.0
    } else {
        0.0
    };
    for level in &mut bar.levels {
        level.bid_imbalance = false;
        level.ask_imbalance = false;
        level.stacked_bid_imbalance = false;
        level.stacked_ask_imbalance = false;
    }
    for index in 0..bar.levels.len() {
        let level = bar.levels[index].level;
        let lower_bid = index
            .checked_sub(1)
            .and_then(|lower| {
                (bar.levels[lower].level == level - 1).then_some(bar.levels[lower].bid_volume)
            })
            .unwrap_or(0.0);
        let upper_ask = bar
            .levels
            .get(index + 1)
            .filter(|upper| upper.level == level + 1)
            .map_or(0.0, |upper| upper.ask_volume);
        let ask = bar.levels[index].ask_volume;
        let bid = bar.levels[index].bid_volume;
        bar.levels[index].ask_imbalance = dominant(ask, lower_bid, options);
        bar.levels[index].bid_imbalance = dominant(bid, upper_ask, options);
    }
    mark_stacks(&mut bar.levels, options.consecutive_levels as usize, true);
    mark_stacks(&mut bar.levels, options.consecutive_levels as usize, false);

    if let Some(poc) = bar.levels.iter().max_by(|left, right| {
        left.total_volume
            .total_cmp(&right.total_volume)
            .then_with(|| {
                let left_distance = (left.price - bar.close).abs();
                let right_distance = (right.price - bar.close).abs();
                right_distance.total_cmp(&left_distance)
            })
            .then_with(|| right.level.cmp(&left.level))
    }) {
        bar.poc_level = poc.level;
        bar.poc_price = poc.price;
    }
}

fn dominant(value: f64, opposite: f64, options: FootprintImbalanceOptions) -> bool {
    value >= options.minimum_volume && (opposite == 0.0 || value / opposite >= options.ratio)
}

fn mark_stacks(levels: &mut [FootprintLevel], minimum: usize, ask: bool) {
    let mut start = 0;
    while start < levels.len() {
        let imbalanced = if ask {
            levels[start].ask_imbalance
        } else {
            levels[start].bid_imbalance
        };
        if !imbalanced {
            start += 1;
            continue;
        }
        let mut end = start + 1;
        while end < levels.len()
            && levels[end].level == levels[end - 1].level + 1
            && if ask {
                levels[end].ask_imbalance
            } else {
                levels[end].bid_imbalance
            }
        {
            end += 1;
        }
        if end - start >= minimum {
            for level in &mut levels[start..end] {
                if ask {
                    level.stacked_ask_imbalance = true;
                } else {
                    level.stacked_bid_imbalance = true;
                }
            }
        }
        start = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DrawingKind, DrawingPoint};
    use aeris_charts_render::draw_list::{LineStyle, Prim, TextAlign};

    /// The frame's footprint primitives with each square volume bar and POC badge (a zero-radius
    /// `RoundRect`) read as a plain filled rect, so geometry assertions stay primitive-agnostic.
    /// A bordered bar must carry its own color at full opacity as the border.
    fn flatten_bars(prims: &[Prim]) -> Vec<Prim> {
        prims
            .iter()
            .map(|primitive| match primitive {
                Prim::RoundRect {
                    x,
                    y,
                    w,
                    h,
                    radii: [0.0, 0.0, 0.0, 0.0],
                    fill,
                    border_width,
                    border_color,
                } if fill.a() > 0 => {
                    if *border_width > 0.0 {
                        assert_eq!(*border_color, fill.solid(), "bar border is its solid color");
                    }
                    Prim::Rect {
                        rect: aeris_charts_render::draw_list::IRect {
                            x: *x as i32,
                            y: *y as i32,
                            w: *w as i32,
                            h: *h as i32,
                        },
                        color: *fill,
                    }
                }
                other => other.clone(),
            })
            .collect()
    }

    fn trade(
        timestamp_micros: i64,
        price: f64,
        volume: f64,
        side: AggressorSide,
    ) -> FootprintTrade {
        FootprintTrade {
            timestamp_micros,
            price,
            volume,
            aggressor: side,
            bid: None,
            ask: None,
            sequence: None,
            trade_id: None,
            conditions: 0,
            session_id: Some(1),
        }
    }

    #[test]
    fn default_footprint_roles_use_the_order_flow_buy_and_sell_tokens() {
        let visual = FootprintVisualOptions::default();
        for color in [
            visual.ask_color,
            visual.positive_delta_color,
            visual.stacked_ask_color,
        ] {
            assert_eq!(
                color,
                Color::rgb(
                    DEFAULT_POSITIVE_RGB.0,
                    DEFAULT_POSITIVE_RGB.1,
                    DEFAULT_POSITIVE_RGB.2
                )
            );
        }
        for color in [
            visual.bid_color,
            visual.negative_delta_color,
            visual.stacked_bid_color,
        ] {
            assert_eq!(
                color,
                Color::rgb(
                    DEFAULT_NEGATIVE_RGB.0,
                    DEFAULT_NEGATIVE_RGB.1,
                    DEFAULT_NEGATIVE_RGB.2
                )
            );
        }
        assert_eq!(
            visual.poc_color,
            Color::rgb(DEFAULT_POC_RGB.0, DEFAULT_POC_RGB.1, DEFAULT_POC_RGB.2),
            "the POC is yellow in both themes"
        );
        assert_eq!(visual.cell_mode, FootprintCellMode::BidAskProfile);
        assert_eq!(visual.text_color, None);
    }

    #[test]
    fn tick_truth_drives_levels_poc_and_non_final_delta_extrema() {
        let mut aggregator = FootprintAggregator::new(FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            bars: FootprintBarAggregation::Time {
                interval_micros: 60_000_000,
                anchor_micros: 0,
            },
            imbalance: FootprintImbalanceOptions {
                ratio: 10.0,
                minimum_volume: 1_000.0,
                consecutive_levels: 3,
            },
        })
        .unwrap();
        aggregator
            .set_trades(vec![
                trade(1_000_000, 100.0, 10.0, AggressorSide::Buy),
                trade(2_000_000, 101.0, 7.0, AggressorSide::Sell),
                trade(3_000_000, 101.0, 8.0, AggressorSide::Sell),
                trade(4_000_000, 100.0, 6.0, AggressorSide::Buy),
            ])
            .unwrap();

        let bar = &aggregator.bars()[0];
        assert_eq!(
            (bar.bid_volume, bar.ask_volume, bar.total_volume),
            (15.0, 16.0, 31.0)
        );
        assert_eq!((bar.delta, bar.max_delta, bar.min_delta), (1.0, 10.0, -5.0));
        assert_eq!(
            (bar.open, bar.high, bar.low, bar.close),
            (100.0, 101.0, 100.0, 100.0)
        );
        assert_eq!((bar.poc_price, bar.session_delta), (100.0, 1.0));
        assert_eq!(bar.levels.len(), 2);
        assert_eq!(
            (bar.levels[0].bid_volume, bar.levels[0].ask_volume),
            (0.0, 16.0)
        );
        assert_eq!(
            (bar.levels[1].bid_volume, bar.levels[1].ask_volume),
            (15.0, 0.0)
        );
    }

    #[test]
    fn stacked_imbalances_mark_complete_bid_and_ask_runs() {
        let options = FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            bars: FootprintBarAggregation::Time {
                interval_micros: 60_000_000,
                anchor_micros: 0,
            },
            imbalance: FootprintImbalanceOptions {
                ratio: 3.0,
                minimum_volume: 20.0,
                consecutive_levels: 2,
            },
        };
        let mut ask = FootprintAggregator::new(options).unwrap();
        ask.set_trades(vec![
            trade(1, 100.0, 10.0, AggressorSide::Sell),
            trade(2, 101.0, 40.0, AggressorSide::Buy),
            trade(3, 101.0, 10.0, AggressorSide::Sell),
            trade(4, 102.0, 50.0, AggressorSide::Buy),
        ])
        .unwrap();
        let levels = &ask.bars()[0].levels;
        assert!(!levels[0].stacked_ask_imbalance);
        assert!(levels[1].ask_imbalance && levels[1].stacked_ask_imbalance);
        assert!(levels[2].ask_imbalance && levels[2].stacked_ask_imbalance);

        let mut bid = FootprintAggregator::new(options).unwrap();
        bid.set_trades(vec![
            trade(1, 100.0, 50.0, AggressorSide::Sell),
            trade(2, 101.0, 10.0, AggressorSide::Buy),
            trade(3, 101.0, 40.0, AggressorSide::Sell),
            trade(4, 102.0, 10.0, AggressorSide::Buy),
        ])
        .unwrap();
        let levels = &bid.bars()[0].levels;
        assert!(levels[0].bid_imbalance && levels[0].stacked_bid_imbalance);
        assert!(levels[1].bid_imbalance && levels[1].stacked_bid_imbalance);
        assert!(!levels[2].stacked_bid_imbalance);
    }

    #[test]
    fn host_side_quote_rule_tick_rule_and_ambiguity_are_deterministic() {
        let mut aggregator = FootprintAggregator::new(FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            ..FootprintAggregationOptions::default()
        })
        .unwrap();
        let mut first = trade(1, 100.0, 2.0, AggressorSide::Unknown);
        first.bid = Some(99.0);
        first.ask = Some(100.0);
        let equal = trade(2, 100.0, 3.0, AggressorSide::Unknown);
        let lower = trade(3, 99.0, 5.0, AggressorSide::Unknown);
        aggregator.set_trades(vec![first, equal, lower]).unwrap();
        let bar = &aggregator.bars()[0];
        assert_eq!(
            (bar.ask_volume, bar.bid_volume, bar.unknown_volume),
            (5.0, 5.0, 0.0)
        );

        let mut ambiguous = FootprintAggregator::new(FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            ..FootprintAggregationOptions::default()
        })
        .unwrap();
        ambiguous
            .set_trades(vec![trade(1, 100.0, 4.0, AggressorSide::Unknown)])
            .unwrap();
        assert_eq!(ambiguous.bars()[0].unknown_volume, 4.0);
    }

    #[test]
    fn late_event_rebuild_matches_sorted_history_and_live_tip_is_incremental() {
        let options = FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            ..FootprintAggregationOptions::default()
        };
        let first = trade(1, 100.0, 8.0, AggressorSide::Buy);
        let late = trade(2, 100.0, 20.0, AggressorSide::Sell);
        let last = trade(3, 100.0, 15.0, AggressorSide::Buy);
        let mut streamed = FootprintAggregator::new(options).unwrap();
        streamed.update_trade(first.clone()).unwrap();
        streamed.update_trade(last.clone()).unwrap();
        assert_eq!(streamed.work_stats().incremental_ticks, 2);
        streamed.update_trade(late.clone()).unwrap();
        assert_eq!(streamed.work_stats().historical_rebuilds, 1);

        let mut historical = FootprintAggregator::new(options).unwrap();
        historical.set_trades(vec![first, late, last]).unwrap();
        assert_eq!(streamed.bars(), historical.bars());
        assert_eq!(
            (streamed.bars()[0].max_delta, streamed.bars()[0].min_delta),
            (8.0, -12.0)
        );
    }

    #[test]
    fn historical_batch_merges_final_tape_with_one_rebuild() {
        let options = FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            ..FootprintAggregationOptions::default()
        };
        let mut aggregator = FootprintAggregator::new(options).unwrap();
        let mut history = (0..100)
            .map(|index| {
                let mut event = trade(
                    index * 1_000,
                    100.0 + (index % 3) as f64,
                    1.0,
                    AggressorSide::Buy,
                );
                event.trade_id = Some(index as u64);
                event
            })
            .collect::<Vec<_>>();
        aggregator.set_trades(history.clone()).unwrap();
        aggregator.reset_work_stats();

        let corrections = [10, 30, 70]
            .into_iter()
            .map(|index| {
                let mut event = history[index].clone();
                event.volume = 5.0;
                event.aggressor = AggressorSide::Sell;
                history[index] = event.clone();
                event
            })
            .collect();
        assert_eq!(
            aggregator.update_trades(corrections).unwrap(),
            FootprintUpdateKind::Historical
        );
        assert_eq!(
            aggregator.work_stats(),
            FootprintWorkStats {
                incremental_ticks: 0,
                historical_rebuilds: 1,
                rebuilt_ticks: 100,
                skipped_sealed_trades: 0,
            }
        );

        let mut expected = FootprintAggregator::new(options).unwrap();
        expected.set_trades(history).unwrap();
        assert_eq!(aggregator.bars(), expected.bars());
    }

    /// A live-shaped tape: second-spaced prints over 10-second bars, every third print without a
    /// provider aggressor so tick-rule classification carries state across the tape.
    fn late_test_tape(count: i64) -> Vec<FootprintTrade> {
        (1..=count)
            .map(|index| {
                let side = match index % 3 {
                    0 => AggressorSide::Unknown,
                    1 => AggressorSide::Buy,
                    _ => AggressorSide::Sell,
                };
                let mut print = trade(
                    index * 1_000_000,
                    100.0 + ((index * 7) % 11) as f64,
                    (index % 5 + 1) as f64,
                    side,
                );
                print.sequence = Some(index as u64);
                print.trade_id = Some(index as u64);
                print
            })
            .collect()
    }

    fn late_test_options() -> FootprintAggregationOptions {
        FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            bars: FootprintBarAggregation::Time {
                interval_micros: 10_000_000,
                anchor_micros: 0,
            },
            ..FootprintAggregationOptions::default()
        }
    }

    #[test]
    fn sealing_and_eviction_keep_bars_and_checkpoints_without_rebuilding() {
        let mut live = FootprintAggregator::new(late_test_options()).unwrap();
        live.set_trades(late_test_tape(20_000)).unwrap();
        let before = live.work_stats();
        let original = live.bars().to_vec();
        let released = live.raw_trades_of_bars(600);
        assert_eq!(live.seal_bars(600), released);
        assert_eq!(live.sealed_bar_count(), 600);
        assert_eq!(live.trades().len(), 20_000 - released);
        assert_eq!(live.bars(), original.as_slice(), "sealing changes no bar");
        assert_eq!(live.work_stats().rebuilt_ticks, before.rebuilt_ticks);

        live.evict_sealed_bars(500);
        assert_eq!(live.work_stats().rebuilt_ticks, before.rebuilt_ticks);
        assert_eq!(live.sealed_bar_count(), 100);
        let retained = &original[500..];
        let mut rebuilt = live.clone();
        rebuilt.rebuild();
        assert_eq!(
            live.bars(),
            rebuilt.bars(),
            "raw bars rebuild exactly after sealed ones"
        );
        assert_eq!(live.bars().len(), retained.len());
        for (index, (bar, original)) in live.bars().iter().zip(retained).enumerate() {
            assert_eq!(bar.logical_index, index as u64);
            assert_eq!(
                FootprintBar {
                    logical_index: original.logical_index - 500,
                    ..original.clone()
                },
                *bar
            );
        }

        // Rebased checkpoints keep a late print after retention bounded and exact.
        let mut late = trade(19_995_500_000, 103.0, 2.0, AggressorSide::Buy);
        late.sequence = Some(19_995);
        late.trade_id = Some(2_000_000);
        let before_late = live.work_stats();
        live.update_trades(vec![late.clone()]).unwrap();
        rebuilt.update_trades(vec![late]).unwrap();
        rebuilt.rebuild();
        assert!(
            live.work_stats().rebuilt_ticks - before_late.rebuilt_ticks
                <= REPLAY_CHECKPOINT_INTERVAL + 16
        );
        assert_eq!(live.bars(), rebuilt.bars());
    }

    #[test]
    fn backward_replay_seek_restores_nearest_bounded_checkpoint() {
        let options = FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            bars: FootprintBarAggregation::Trades { trades_per_bar: 10 },
            ..FootprintAggregationOptions::default()
        };
        let tape = (1..=3_000)
            .map(|timestamp| {
                trade(
                    timestamp,
                    100.0 + (timestamp % 5) as f64,
                    1.0,
                    AggressorSide::Buy,
                )
            })
            .collect::<Vec<_>>();
        let mut replay = FootprintAggregator::new(options).unwrap();
        replay.set_trades(tape.clone()).unwrap();

        let seek = replay.set_replay_clock_micros(Some(2_300)).unwrap();
        assert_eq!(seek.visible_trades, 2_300);
        assert_eq!(seek.rebuilt_trades, 2_300 - 2_048);
        assert!(replay.replay_checkpoints.len() <= MAX_REPLAY_CHECKPOINTS);

        let mut expected = FootprintAggregator::new(options).unwrap();
        expected.set_trades(tape[..2_300].to_vec()).unwrap();
        assert_eq!(replay.bars(), expected.bars());

        let checkpoint_seek = replay.set_replay_clock_micros(Some(2_048)).unwrap();
        assert_eq!(checkpoint_seek.rebuilt_trades, 0);
        let mut expected = FootprintAggregator::new(options).unwrap();
        expected.set_trades(tape[..2_048].to_vec()).unwrap();
        assert_eq!(replay.bars(), expected.bars());
    }

    #[test]
    fn session_change_resets_cumulative_delta_and_forces_a_bar_boundary() {
        let mut aggregator = FootprintAggregator::new(FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            ..FootprintAggregationOptions::default()
        })
        .unwrap();
        let first = trade(1, 100.0, 7.0, AggressorSide::Buy);
        let mut second = trade(2, 100.0, 3.0, AggressorSide::Sell);
        second.session_id = Some(2);
        aggregator.set_trades(vec![first, second]).unwrap();
        assert_eq!(aggregator.bars().len(), 2);
        assert_eq!(aggregator.bars()[0].session_delta, 7.0);
        assert_eq!(aggregator.bars()[1].session_delta, -3.0);
    }

    #[test]
    fn time_trade_and_volume_bar_modes_have_stable_boundaries() {
        let tape = vec![
            trade(1, 100.0, 4.0, AggressorSide::Buy),
            trade(2, 100.0, 4.0, AggressorSide::Buy),
            trade(3, 100.0, 4.0, AggressorSide::Buy),
            trade(4, 100.0, 4.0, AggressorSide::Buy),
            trade(5, 100.0, 4.0, AggressorSide::Buy),
        ];
        let mut trades = FootprintAggregator::new(FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            bars: FootprintBarAggregation::Trades { trades_per_bar: 2 },
            ..FootprintAggregationOptions::default()
        })
        .unwrap();
        trades.set_trades(tape.clone()).unwrap();
        assert_eq!(
            trades
                .bars()
                .iter()
                .map(|bar| bar.trade_count)
                .collect::<Vec<_>>(),
            vec![2, 2, 1]
        );

        let mut volume = FootprintAggregator::new(FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            bars: FootprintBarAggregation::Volume {
                volume_per_bar: 10.0,
            },
            ..FootprintAggregationOptions::default()
        })
        .unwrap();
        volume.set_trades(tape).unwrap();
        assert_eq!(
            volume
                .bars()
                .iter()
                .map(|bar| bar.total_volume)
                .collect::<Vec<_>>(),
            vec![12.0, 8.0]
        );
    }

    #[test]
    fn range_bar_mode_closes_on_tick_span_without_splitting_the_trigger_trade() {
        let mut range = FootprintAggregator::new(FootprintAggregationOptions {
            tick_size: 0.25,
            ticks_per_row: 1,
            bars: FootprintBarAggregation::Range { range_ticks: 4 },
            ..FootprintAggregationOptions::default()
        })
        .unwrap();
        range
            .set_trades(vec![
                trade(1, 100.00, 1.0, AggressorSide::Buy),
                trade(2, 100.75, 2.0, AggressorSide::Buy),
                trade(3, 101.00, 3.0, AggressorSide::Buy),
                trade(4, 101.25, 4.0, AggressorSide::Buy),
            ])
            .unwrap();
        assert_eq!(range.bars().len(), 2);
        assert_eq!(range.bars()[0].trade_count, 3);
        assert_eq!(range.bars()[0].high, 101.0);
        assert_eq!(range.bars()[1].trade_count, 1);
        assert_eq!(range.bars()[1].open, 101.25);
    }

    #[test]
    fn logical_bar_sequence_keeps_subsecond_bars_and_gap_times_distinct() {
        let mut aggregator = FootprintAggregator::new(FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            bars: FootprintBarAggregation::Trades { trades_per_bar: 1 },
            ..FootprintAggregationOptions::default()
        })
        .unwrap();
        aggregator
            .set_trades(vec![
                trade(1_000_001, 100.0, 1.0, AggressorSide::Buy),
                trade(1_000_002, 101.0, 1.0, AggressorSide::Buy),
                trade(9_000_000, 102.0, 1.0, AggressorSide::Buy),
            ])
            .unwrap();
        let sequence = aggregator.bar_sequence();
        assert_eq!(sequence.len(), 3);
        assert_eq!(
            sequence.iter().collect::<Vec<_>>(),
            vec![
                BarSequencePoint {
                    logical_index: 0,
                    open_timestamp_micros: 1_000_001,
                    close_timestamp_micros: 1_000_001,
                },
                BarSequencePoint {
                    logical_index: 1,
                    open_timestamp_micros: 1_000_002,
                    close_timestamp_micros: 1_000_002,
                },
                BarSequencePoint {
                    logical_index: 2,
                    open_timestamp_micros: 9_000_000,
                    close_timestamp_micros: 9_000_000,
                },
            ]
        );
        assert_eq!(aggregator.bars()[0].start_timestamp_micros / 1_000_000, 1);
        assert_eq!(aggregator.bars()[1].start_timestamp_micros / 1_000_000, 1);
        assert_eq!(aggregator.bars()[2].start_timestamp_micros / 1_000_000, 9);
    }

    #[test]
    fn logical_bar_sequence_mapping_rebases_prepend_without_merging_same_second_bars() {
        let options = FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            bars: FootprintBarAggregation::Trades { trades_per_bar: 1 },
            ..FootprintAggregationOptions::default()
        };
        let mut old = FootprintAggregator::new(options).unwrap();
        old.set_trades(vec![
            trade(1_000_001, 100.0, 1.0, AggressorSide::Buy),
            trade(1_000_002, 101.0, 1.0, AggressorSide::Buy),
            trade(9_000_000, 102.0, 1.0, AggressorSide::Buy),
        ])
        .unwrap();
        let old_anchor = old.bar_sequence().get(1).unwrap();

        let mut rebuilt = FootprintAggregator::new(options).unwrap();
        rebuilt
            .set_trades(vec![
                trade(500_000, 99.0, 1.0, AggressorSide::Buy),
                trade(1_000_001, 100.0, 1.0, AggressorSide::Buy),
                trade(1_000_002, 101.0, 1.0, AggressorSide::Buy),
                trade(9_000_000, 102.0, 1.0, AggressorSide::Buy),
            ])
            .unwrap();
        let mapping = BarSequenceMapping::between(old.bar_sequence(), rebuilt.bar_sequence());
        assert_eq!(mapping.map_logical_index(old_anchor.logical_index), Some(2));
        assert_eq!(
            mapping.rebase_anchor(old_anchor, rebuilt.bar_sequence()),
            rebuilt.bar_sequence().get(2)
        );
        assert!(!mapping.is_empty());
    }

    #[test]
    fn non_time_sequence_rebuild_rebases_drawing_anchors_by_full_resolution_bar_identity() {
        let mut chart = ChartEngine::new(800.0, 420.0, 1.0);
        let id = chart
            .add_footprint_series(FootprintSeriesOptions {
                aggregation: FootprintAggregationOptions {
                    tick_size: 1.0,
                    ticks_per_row: 1,
                    bars: FootprintBarAggregation::Trades { trades_per_bar: 1 },
                    ..FootprintAggregationOptions::default()
                },
                ..FootprintSeriesOptions::default()
            })
            .unwrap();
        chart
            .set_footprint_trades(
                id,
                vec![
                    trade(2_000_001, 100.0, 1.0, AggressorSide::Buy),
                    trade(3_000_001, 101.0, 1.0, AggressorSide::Buy),
                ],
            )
            .unwrap();
        let drawing = chart
            .add_drawing(
                DrawingKind::TrendLine,
                0,
                vec![
                    DrawingPoint {
                        logical: 0.5,
                        price: 100.0,
                    },
                    DrawingPoint {
                        logical: 1.0,
                        price: 101.0,
                    },
                ],
                None,
            )
            .unwrap();

        chart
            .update_footprint_trade(id, trade(1_000_001, 99.0, 1.0, AggressorSide::Buy))
            .unwrap();

        let points = &chart.drawing(drawing).unwrap().points;
        assert_eq!(points[0].logical, 1.5);
        assert_eq!(points[1].logical, 2.0);
    }

    #[test]
    fn invalid_or_off_grid_batches_are_atomic() {
        let mut aggregator = FootprintAggregator::new(FootprintAggregationOptions {
            tick_size: 0.25,
            ticks_per_row: 1,
            ..FootprintAggregationOptions::default()
        })
        .unwrap();
        aggregator
            .set_trades(vec![trade(1, 100.25, 1.0, AggressorSide::Buy)])
            .unwrap();
        let before = aggregator.bars().to_vec();
        let error = aggregator
            .set_trades(vec![trade(2, 100.30, 1.0, AggressorSide::Buy)])
            .unwrap_err();
        assert_eq!(error, FootprintError::OffGridPrice { index: 0 });
        assert_eq!(aggregator.bars(), before);
    }

    #[test]
    fn trade_id_correction_replaces_source_truth_and_rebuilds_delta_path() {
        let mut aggregator = FootprintAggregator::new(FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            ..FootprintAggregationOptions::default()
        })
        .unwrap();
        let mut original = trade(1, 100.0, 12.0, AggressorSide::Buy);
        original.trade_id = Some(77);
        aggregator.set_trades(vec![original]).unwrap();

        let mut correction = trade(1, 100.0, 5.0, AggressorSide::Sell);
        correction.trade_id = Some(77);
        assert_eq!(
            aggregator.update_trade(correction).unwrap(),
            FootprintUpdateKind::Historical
        );
        let bar = &aggregator.bars()[0];
        assert_eq!(
            (bar.bid_volume, bar.ask_volume, bar.delta),
            (5.0, 0.0, -5.0)
        );
        assert_eq!((bar.max_delta, bar.min_delta), (0.0, -5.0));
        assert_eq!(aggregator.trades().len(), 1);
    }

    #[test]
    fn session_correction_validates_final_tape_and_collision_failure_is_atomic() {
        let mut chart = ChartEngine::new(800.0, 420.0, 1.0);
        chart
            .configure_footprint_series(
                0,
                FootprintSeriesOptions {
                    aggregation: FootprintAggregationOptions {
                        tick_size: 1.0,
                        ticks_per_row: 1,
                        ..FootprintAggregationOptions::default()
                    },
                    visual: FootprintVisualOptions::default(),
                },
            )
            .unwrap();
        let mut original = trade(1_000_000, 100.0, 4.0, AggressorSide::Buy);
        original.trade_id = Some(7);
        chart
            .set_footprint_trades(0, vec![original.clone()])
            .unwrap();

        let mut correction = original;
        correction.session_id = Some(2);
        assert_eq!(
            chart.update_footprint_trade(0, correction).unwrap(),
            FootprintUpdateKind::Historical
        );
        assert_eq!(chart.footprint_bars(0).unwrap()[0].session_id, Some(2));

        let before_bars = chart.footprint_bars(0).unwrap().to_vec();
        let before_stats = chart.footprint_work_stats(0).unwrap();
        let mut collision = trade(2_000_000, 101.0, 2.0, AggressorSide::Sell);
        collision.session_id = Some(3);
        assert_eq!(
            chart.update_footprint_trade(0, collision).unwrap_err(),
            FootprintError::ProjectionTimeCollision
        );
        assert_eq!(chart.footprint_bars(0).unwrap(), before_bars);
        assert_eq!(chart.footprint_work_stats(0).unwrap(), before_stats);
    }

    #[test]
    fn tick_size_owns_named_scale_format_autoscale_and_outer_cell_hit_bounds() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.5);
        let target = chart
            .add_price_scale(
                0,
                "footprint-dedicated",
                crate::PriceScaleSide::Right,
                None,
                true,
            )
            .unwrap();
        assert!(chart.try_set_series_pane_and_scale(0, 0, Some(1.0), "footprint-dedicated"));
        chart
            .configure_footprint_series(
                0,
                FootprintSeriesOptions {
                    aggregation: FootprintAggregationOptions {
                        tick_size: 1.0,
                        ticks_per_row: 1,
                        ..FootprintAggregationOptions::default()
                    },
                    visual: FootprintVisualOptions::default(),
                },
            )
            .unwrap();
        chart
            .set_footprint_trades(0, vec![trade(1_000_000, 100.0, 4.0, AggressorSide::Buy)])
            .unwrap();
        chart.time_scale.set_width(800.0);
        chart.fit_content();
        chart.build_frame();

        assert_eq!(
            chart.price_scale_id_for_target(0, target),
            Some("footprint-dedicated")
        );
        let options: serde_json::Value =
            serde_json::from_str(&chart.series_options_json(0).unwrap()).unwrap();
        assert_eq!(options["price_format"]["precision"], 0);
        assert_eq!(options["price_format"]["min_move"], 1.0);
        let range = chart.price_scale_visible_range_for(0, target).unwrap();
        assert!(range.0 <= 99.5 && range.1 >= 100.5, "range was {range:?}");

        let x = chart.logical_to_coordinate(0.0).unwrap();
        let outer_cell_y = chart.series_price_to_coordinate(0, 100.45).unwrap();
        assert!(chart.hit_test_one_series(0, x, outer_cell_y).is_some());
    }

    #[test]
    fn chart_series_projects_scale_rows_but_keeps_tick_derived_queries() {
        let mut chart = ChartEngine::new(800.0, 420.0, 1.0);
        chart
            .configure_footprint_series(
                0,
                FootprintSeriesOptions {
                    aggregation: FootprintAggregationOptions {
                        tick_size: 1.0,
                        ticks_per_row: 1,
                        bars: FootprintBarAggregation::Time {
                            interval_micros: 60_000_000,
                            anchor_micros: 0,
                        },
                        imbalance: FootprintImbalanceOptions::default(),
                    },
                    visual: FootprintVisualOptions::default(),
                },
            )
            .unwrap();
        chart
            .set_footprint_trades(
                0,
                vec![
                    trade(1_000_000, 100.0, 10.0, AggressorSide::Buy),
                    trade(2_000_000, 100.0, 18.0, AggressorSide::Sell),
                    trade(61_000_000, 101.0, 7.0, AggressorSide::Buy),
                ],
            )
            .unwrap();

        assert_eq!(chart.series_kind(0), Some(SeriesKind::Footprint));
        assert_eq!(chart.data_layer().series_data(0).unwrap().0.len(), 2);
        assert_eq!(chart.footprint_bars(0).unwrap().len(), 2);
        assert_eq!(chart.footprint_bar(0, 0).unwrap().delta, -8.0);
        assert_eq!(chart.footprint_bar(0, 0).unwrap().max_delta, 10.0);
        assert_eq!(chart.footprint_bar(0, 0).unwrap().min_delta, -8.0);

        let update = chart
            .update_footprint_trade(0, trade(62_000_000, 102.0, 4.0, AggressorSide::Sell))
            .unwrap();
        assert_eq!(update, FootprintUpdateKind::Tip);
        assert_eq!(chart.data_layer().series_data(0).unwrap().0.len(), 2);
        assert_eq!(chart.footprint_bar(0, 1).unwrap().close, 102.0);
        assert!(chart.footprint_work_stats(0).unwrap().incremental_ticks > 0);

        let historical = chart
            .update_footprint_trade(0, trade(1_500_000, 100.0, 20.0, AggressorSide::Buy))
            .unwrap();
        assert_eq!(historical, FootprintUpdateKind::Historical);
        assert_eq!(chart.data_layer().series_data(0).unwrap().0.len(), 2);
        assert_eq!(chart.footprint_bar(0, 0).unwrap().delta, 12.0);
    }

    #[test]
    fn retained_time_footprint_appends_live_bars_like_a_full_reinstall() {
        let options = FootprintSeriesOptions {
            aggregation: FootprintAggregationOptions {
                tick_size: 1.0,
                ticks_per_row: 1,
                bars: FootprintBarAggregation::Time {
                    interval_micros: 1_000_000,
                    anchor_micros: 0,
                },
                imbalance: FootprintImbalanceOptions::default(),
            },
            visual: FootprintVisualOptions::default(),
        };
        let history = (1..=4)
            .map(|second| {
                trade(
                    second * 1_000_000,
                    100.0 + second as f64,
                    1.0,
                    AggressorSide::Buy,
                )
            })
            .collect::<Vec<_>>();
        let live = vec![
            trade(4_500_000, 90.0, 2.0, AggressorSide::Sell),
            trade(5_000_000, 106.0, 3.0, AggressorSide::Buy),
            trade(6_000_000, 107.0, 1.0, AggressorSide::Buy),
        ];

        // A retention cap must not force time bars through a full reinstall per live batch:
        // timestamps key the suffix, so the appended result matches a fresh projection.
        let mut live_chart = ChartEngine::new(600.0, 400.0, 1.0);
        live_chart
            .configure_footprint_series(0, options.clone())
            .unwrap();
        live_chart.set_footprint_trades(0, history.clone()).unwrap();
        assert!(live_chart.set_series_max_points(0, Some(3)));
        let update = live_chart.update_footprint_trades(0, live.clone()).unwrap();
        assert_eq!(update, FootprintUpdateKind::Tip);

        let mut fresh = ChartEngine::new(600.0, 400.0, 1.0);
        fresh.configure_footprint_series(0, options).unwrap();
        fresh
            .set_footprint_trades(0, history.into_iter().chain(live).collect())
            .unwrap();
        assert!(fresh.set_series_max_points(0, Some(3)));

        assert_eq!(live_chart.footprint_bars(0), fresh.footprint_bars(0));
        assert_eq!(
            live_chart.data_layer().series_data(0),
            fresh.data_layer().series_data(0)
        );
    }

    #[test]
    fn non_time_footprint_projection_uses_sequence_labels_without_timestamp_collisions() {
        let mut chart = ChartEngine::new(800.0, 420.0, 1.0);
        let id = chart
            .add_footprint_series(FootprintSeriesOptions {
                aggregation: FootprintAggregationOptions {
                    tick_size: 1.0,
                    ticks_per_row: 1,
                    bars: FootprintBarAggregation::Trades { trades_per_bar: 1 },
                    ..FootprintAggregationOptions::default()
                },
                ..FootprintSeriesOptions::default()
            })
            .unwrap();
        chart
            .set_footprint_trades(
                id,
                vec![
                    trade(1_000_001, 100.0, 1.0, AggressorSide::Buy),
                    trade(1_000_002, 101.0, 1.0, AggressorSide::Buy),
                    trade(9_000_000, 102.0, 1.0, AggressorSide::Buy),
                ],
            )
            .unwrap();
        assert_eq!(chart.data_layer().merged_times(), &[0, 1, 2]);
        assert_eq!(chart.time_to_index(1.000002, false), Some(1));
        chart.time_scale.set_width(800.0);
        chart.build_frame();
        let gap_x = chart.time_scale.index_to_coordinate(2);
        assert_eq!(chart.coordinate_to_time(gap_x), Some(9.0));
        assert_eq!(chart.series_data(id)[0].time, 1);
        assert_eq!(
            chart
                .value_snapshot(Some(2))
                .into_iter()
                .find(|snapshot| snapshot.series_id == id)
                .and_then(|snapshot| snapshot.time),
            Some(9)
        );
        assert!(chart.set_crosshair_position(101.0, 1.000002, id));
        assert_eq!(chart.crosshair_sync_position().unwrap().time, 1.000002);
    }

    #[test]
    fn removing_the_last_non_time_series_retires_the_sequence_axis() {
        let mut chart = ChartEngine::new(600.0, 400.0, 1.0);
        let footprint = chart
            .add_footprint_series(FootprintSeriesOptions {
                aggregation: FootprintAggregationOptions {
                    tick_size: 1.0,
                    ticks_per_row: 1,
                    bars: FootprintBarAggregation::Trades { trades_per_bar: 1 },
                    ..FootprintAggregationOptions::default()
                },
                ..FootprintSeriesOptions::default()
            })
            .unwrap();
        chart
            .set_footprint_trades(
                footprint,
                vec![trade(1_000_001, 100.0, 1.0, AggressorSide::Buy)],
            )
            .unwrap();
        assert!(chart.sequence_points().is_some());
        assert!(chart.remove_series(footprint));
        assert!(chart.sequence_points().is_none());
    }

    #[test]
    fn non_time_sequence_indices_remain_chart_local_after_retention_trims_absolute_bars() {
        let mut chart = ChartEngine::new(600.0, 400.0, 1.0);
        let id = chart
            .add_footprint_series(FootprintSeriesOptions {
                aggregation: FootprintAggregationOptions {
                    tick_size: 1.0,
                    ticks_per_row: 1,
                    bars: FootprintBarAggregation::Trades { trades_per_bar: 1 },
                    ..FootprintAggregationOptions::default()
                },
                ..FootprintSeriesOptions::default()
            })
            .unwrap();
        chart
            .set_footprint_trades(
                id,
                vec![
                    trade(1_000_001, 100.0, 1.0, AggressorSide::Buy),
                    trade(2_000_001, 101.0, 1.0, AggressorSide::Buy),
                    trade(3_000_001, 102.0, 1.0, AggressorSide::Buy),
                ],
            )
            .unwrap();
        assert!(chart.set_series_max_points(id, Some(2)));

        let sequence = chart.sequence_points().unwrap();
        assert_eq!(
            sequence
                .iter()
                .map(|point| point.logical_index)
                .collect::<Vec<_>>(),
            vec![0, 1]
        );
        assert_eq!(sequence[0].open_timestamp_micros, 2_000_001);
        assert_eq!(sequence[1].open_timestamp_micros, 3_000_001);
    }

    #[test]
    fn chart_trade_stream_is_shared_by_bound_footprint_dependents() {
        let mut chart = ChartEngine::new(600.0, 400.0, 1.0);
        let stream = chart
            .add_trade_stream(
                "CME:ES",
                FootprintAggregationOptions {
                    tick_size: 1.0,
                    ticks_per_row: 1,
                    ..FootprintAggregationOptions::default()
                },
            )
            .unwrap();
        assert_eq!(
            chart.add_trade_stream("CME:ES", FootprintAggregationOptions::default()),
            Err(FootprintError::InvalidAggregation)
        );
        chart
            .configure_footprint_series(0, FootprintSeriesOptions::default())
            .unwrap();
        let second = chart.add_series(SeriesKind::Footprint);
        chart
            .configure_footprint_series(second, FootprintSeriesOptions::default())
            .unwrap();
        chart.bind_footprint_series_to_stream(0, stream).unwrap();
        chart
            .bind_footprint_series_to_stream(second, stream)
            .unwrap();
        chart
            .set_footprint_trades(0, vec![trade(1, 100.0, 2.0, AggressorSide::Buy)])
            .unwrap();
        assert_eq!(chart.footprint_bars(0), chart.footprint_bars(second));
        let revision = chart.trade_stream_revision(stream).unwrap();
        chart
            .update_footprint_trade(second, trade(2, 101.0, 1.0, AggressorSide::Sell))
            .unwrap();
        assert!(chart.trade_stream_revision(stream).unwrap() > revision);
        assert_eq!(chart.footprint_bars(0), chart.footprint_bars(second));
    }

    #[test]
    fn time_and_sales_is_bounded_filtered_and_uses_canonical_classification() {
        let mut chart = ChartEngine::new(600.0, 400.0, 1.0);
        let stream = chart
            .add_trade_stream("tape", FootprintAggregationOptions::default())
            .unwrap();
        let mut inferred_buy = trade(2, 101.0, 3.0, AggressorSide::Unknown);
        inferred_buy.bid = Some(100.0);
        inferred_buy.ask = Some(101.0);
        chart
            .set_trade_stream_trades(
                stream,
                vec![
                    trade(1, 100.0, 1.0, AggressorSide::Sell),
                    inferred_buy,
                    trade(3, 102.0, 5.0, AggressorSide::Buy),
                ],
            )
            .unwrap();
        let rows = chart
            .time_and_sales(
                stream,
                TimeAndSalesOptions {
                    minimum_volume: 2.0,
                    side: Some(AggressorSide::Buy),
                    max_rows: 2,
                },
            )
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].timestamp_micros, 3);
        assert_eq!(rows[1].timestamp_micros, 2);
        assert_eq!(rows[1].aggressor, AggressorSide::Buy);
        assert_eq!(
            chart.time_and_sales(
                stream,
                TimeAndSalesOptions {
                    max_rows: MAX_TIME_AND_SALES_ROWS + 1,
                    ..TimeAndSalesOptions::default()
                }
            ),
            Err(FootprintError::InvalidTimeAndSalesOptions)
        );
    }

    #[test]
    fn ordinary_candles_share_non_time_trade_stream_bars_and_sequence_identity() {
        let mut chart = ChartEngine::new(600.0, 400.0, 1.0);
        let footprint = chart
            .add_footprint_series(FootprintSeriesOptions {
                aggregation: FootprintAggregationOptions {
                    tick_size: 1.0,
                    ticks_per_row: 1,
                    bars: FootprintBarAggregation::Trades { trades_per_bar: 2 },
                    ..FootprintAggregationOptions::default()
                },
                ..FootprintSeriesOptions::default()
            })
            .unwrap();
        let stream_id = chart
            .series_entry(footprint)
            .unwrap()
            .footprint
            .as_ref()
            .unwrap()
            .trade_stream_id;
        let candles = chart.add_series(SeriesKind::Candlestick);
        chart
            .bind_trade_bar_series_to_stream(candles, stream_id)
            .unwrap();

        chart
            .set_footprint_trades(
                footprint,
                vec![
                    trade(1_000_001, 100.0, 1.0, AggressorSide::Buy),
                    trade(1_000_002, 102.0, 1.0, AggressorSide::Sell),
                    trade(1_000_003, 101.0, 1.0, AggressorSide::Buy),
                ],
            )
            .unwrap();
        let (times, columns) = chart.data_layer().series_data(candles).unwrap();
        assert_eq!(times, &[0, 1]);
        assert_eq!(columns[0], [100.0, 101.0]);
        assert_eq!(columns[1], [102.0, 101.0]);
        assert_eq!(columns[2], [100.0, 101.0]);
        assert_eq!(columns[3], [102.0, 101.0]);
        assert_eq!(chart.sequence_points().unwrap().len(), 2);

        chart
            .update_footprint_trade(footprint, trade(1_000_004, 103.0, 1.0, AggressorSide::Buy))
            .unwrap();
        let (_, columns) = chart.data_layer().series_data(candles).unwrap();
        assert_eq!(columns[0], [100.0, 101.0]);
        assert_eq!(columns[1], [102.0, 103.0]);
        assert_eq!(columns[2], [100.0, 101.0]);
        assert_eq!(columns[3], [102.0, 103.0]);
        let stats = chart.trade_stream_stats(stream_id).unwrap();
        assert_eq!(stats.dependent_count, 1);
        assert_eq!(stats.dependent_rebuilds, 2);
        assert_eq!(stats.dependent_incremental_updates, 1);
    }

    #[test]
    fn trade_bar_binding_rejects_scalar_series_and_releases_stream_dependency_on_remove() {
        let mut chart = ChartEngine::new(600.0, 400.0, 1.0);
        let stream = chart
            .add_trade_stream(
                "CME:ES:volume",
                FootprintAggregationOptions {
                    bars: FootprintBarAggregation::Volume {
                        volume_per_bar: 2.0,
                    },
                    ..FootprintAggregationOptions::default()
                },
            )
            .unwrap();
        let line = chart.add_series(SeriesKind::Line);
        assert_eq!(
            chart.bind_trade_bar_series_to_stream(line, stream),
            Err(FootprintError::UnsupportedTradeBarSeries(line))
        );
        let bars = chart.add_series(SeriesKind::Bar);
        chart.bind_trade_bar_series_to_stream(bars, stream).unwrap();
        assert!(!chart.set_series_max_points(bars, Some(1)));
        chart
            .set_trade_stream_trades(
                stream,
                vec![
                    trade(1_000_001, 100.0, 1.0, AggressorSide::Buy),
                    trade(1_000_002, 101.0, 1.0, AggressorSide::Sell),
                ],
            )
            .unwrap();
        assert_eq!(chart.data_layer().series_data(bars).unwrap().0, &[0]);
        chart
            .update_trade_stream_trade(stream, trade(1_000_003, 102.0, 1.0, AggressorSide::Buy))
            .unwrap();
        assert_eq!(chart.data_layer().series_data(bars).unwrap().0, &[0, 1]);
        assert_eq!(chart.sequence_points().unwrap().len(), 2);
        assert_eq!(chart.trade_stream_stats(stream).unwrap().dependent_count, 1);
        assert!(chart.remove_series(bars));
        assert_eq!(chart.trade_stream_stats(stream).unwrap().dependent_count, 0);
        chart.remove_trade_stream(stream).unwrap();
    }

    #[test]
    fn chart_replay_clock_masks_ordinary_rows_without_discarding_future_updates() {
        let mut chart = ChartEngine::new(600.0, 400.0, 1.0);
        chart
            .set_series_data(
                0,
                &[1.0, 2.0, 3.0],
                &[10.0, 20.0, 30.0],
                &[11.0, 21.0, 31.0],
                &[9.0, 19.0, 29.0],
                &[10.5, 20.5, 30.5],
            )
            .unwrap();
        let sma = chart.add_sma(0, 2).unwrap();

        let stats = chart.set_replay_clock_micros(Some(2_500_000)).unwrap();
        assert_eq!(stats.stream_count, 0);
        assert_eq!(chart.replay_clock_micros(), Some(2_500_000));
        assert_eq!(chart.data_layer().merged_times(), &[1, 2]);
        assert_eq!(chart.data_layer().series_data(0).unwrap().0, &[1, 2]);
        assert_eq!(chart.data_layer().series_data(sma).unwrap().0, &[2]);
        chart.fit_content();
        let frame = chart.build_frame();
        assert!(
            frame
                .panes
                .iter()
                .flat_map(|pane| &pane.main)
                .any(|primitive| matches!(primitive, Prim::Text { text, .. } if text == "Replay"))
        );
        assert!(
            frame
                .panes
                .iter()
                .flat_map(|pane| &pane.main)
                .any(|primitive| matches!(
                    primitive,
                    Prim::VLine {
                        style: LineStyle::Dashed,
                        ..
                    }
                ))
        );

        assert!(chart.update_series_bar(0, 4.0, [40.0, 41.0, 39.0, 40.5]));
        assert_eq!(chart.data_layer().merged_times(), &[1, 2]);
        chart.set_replay_clock_micros(Some(4_500_000)).unwrap();
        assert_eq!(chart.data_layer().merged_times(), &[1, 2, 3, 4]);
        assert_eq!(chart.data_layer().series_data(0).unwrap().0, &[1, 2, 3, 4]);
        assert_eq!(chart.data_layer().series_data(sma).unwrap().0, &[2, 3, 4]);
        chart.set_replay_clock_micros(None).unwrap();
        assert_eq!(chart.data_layer().merged_times(), &[1, 2, 3, 4]);
    }

    #[test]
    fn ticks_per_row_groups_adjacent_ticks_into_one_row() {
        let options = FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 5,
            ..FootprintAggregationOptions::default()
        };
        let mut chart = ChartEngine::new(600.0, 400.0, 1.0);
        let series = chart.add_series(SeriesKind::Footprint);
        chart
            .configure_footprint_series(
                series,
                FootprintSeriesOptions {
                    aggregation: options,
                    ..FootprintSeriesOptions::default()
                },
            )
            .unwrap();
        chart
            .set_footprint_trades(
                series,
                vec![
                    trade(1_000_000, 100.0, 1.0, AggressorSide::Buy),
                    trade(1_100_000, 101.0, 2.0, AggressorSide::Sell),
                    trade(1_200_000, 104.0, 3.0, AggressorSide::Buy),
                    trade(1_300_000, 105.0, 4.0, AggressorSide::Buy),
                ],
            )
            .unwrap();
        let bars = chart.footprint_bars(series).unwrap();
        assert_eq!(bars.len(), 1);
        let levels = &bars[0].levels;
        assert_eq!(
            levels.len(),
            2,
            "100-104 share one row; 105 starts the next"
        );
        let lower = levels.iter().find(|level| level.price == 100.0).unwrap();
        assert_eq!(lower.total_volume, 6.0);
        assert_eq!(lower.bid_volume, 2.0);
        assert_eq!(lower.ask_volume, 4.0);
        assert!(
            levels
                .iter()
                .any(|level| level.price == 105.0 && level.total_volume == 4.0)
        );
        // Bar high/low stay exact trade prices; the row extent covers whole rows.
        assert_eq!((bars[0].low, bars[0].high), (100.0, 105.0));
        assert_eq!(
            footprint_row_price_bounds(&options, 100.0, 105.0),
            (99.5, 109.5)
        );
        // Trades are still validated against the instrument tick, not the row.
        assert!(
            chart
                .set_footprint_trades(
                    series,
                    vec![trade(1_400_000, 100.5, 1.0, AggressorSide::Buy)]
                )
                .is_err()
        );
        assert!(
            validate_options(FootprintAggregationOptions {
                ticks_per_row: 0,
                ..options
            })
            .is_err()
        );
    }

    #[test]
    fn generic_ohlc_mutations_cannot_desynchronize_footprint_source_truth() {
        let mut chart = ChartEngine::new(800.0, 420.0, 1.0);
        let id = chart.add_series(SeriesKind::Footprint);
        assert!(chart.footprint_bars(id).is_some());
        chart
            .set_footprint_trades(id, vec![trade(1, 100.0, 3.0, AggressorSide::Buy)])
            .unwrap();
        let source_bar = chart.footprint_bar(id, 0).unwrap().clone();

        assert!(!chart.update_series_bar(id, 60.0, [1.0, 2.0, 0.0, 1.0]));
        assert_eq!(chart.series_pop(id, 1), None);
        assert_eq!(
            chart
                .set_series_data(id, &[60.0], &[1.0], &[2.0], &[0.0], &[1.0])
                .unwrap_err(),
            aeris_charts_core::model::data_validation::ValidationError::UnsupportedSeriesData(id)
        );
        assert_eq!(chart.footprint_bar(id, 0), Some(source_bar));
        assert_eq!(chart.data_layer().series_data(id).unwrap().0.len(), 1);

        chart.convert_series_kind(id, SeriesKind::Candlestick);
        assert_eq!(chart.series_kind(id), Some(SeriesKind::Candlestick));
        chart.convert_series_kind(id, SeriesKind::Footprint);
        assert_eq!(chart.series_kind(id), Some(SeriesKind::Candlestick));

        let removable = chart
            .add_footprint_series(FootprintSeriesOptions::default())
            .unwrap();
        chart
            .set_footprint_trades(removable, vec![trade(2, 100.0, 3.0, AggressorSide::Buy)])
            .unwrap();
        assert!(chart.memory_usage().footprint_capacity_bytes > 0);
        assert!(chart.remove_series(removable));
        assert_eq!(chart.memory_usage().footprint_capacity_bytes, 0);
    }

    #[test]
    fn footprint_frame_owns_numbers_bars_poc_and_stacked_highlights() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        // The bar summary has its own test; leaving it out keeps every primitive here attributable
        // to the cluster.
        let visual = FootprintVisualOptions {
            font_size: 9.0,
            show_bar_summary: false,
            ..FootprintVisualOptions::default()
        };
        let stacked_ask = visual.stacked_ask_color;
        let up = visual.ask_color.solid();
        let visual_bid = visual.bid_color;
        chart
            .configure_footprint_series(
                0,
                FootprintSeriesOptions {
                    aggregation: FootprintAggregationOptions {
                        tick_size: 1.0,
                        ticks_per_row: 1,
                        bars: FootprintBarAggregation::Time {
                            interval_micros: 60_000_000,
                            anchor_micros: 0,
                        },
                        imbalance: FootprintImbalanceOptions {
                            ratio: 3.0,
                            minimum_volume: 20.0,
                            consecutive_levels: 2,
                        },
                    },
                    visual,
                },
            )
            .unwrap();
        chart
            .set_footprint_trades(
                0,
                vec![
                    trade(1, 100.0, 10.0, AggressorSide::Sell),
                    trade(2, 101.0, 40.0, AggressorSide::Buy),
                    trade(3, 101.0, 10.0, AggressorSide::Sell),
                    trade(4, 102.0, 50.0, AggressorSide::Buy),
                ],
            )
            .unwrap();
        chart.time_scale.set_width(800.0);
        chart.fit_content();
        chart.set_bar_spacing(100.0);
        let footprint_prims = |chart: &mut ChartEngine| {
            let frame = chart.build_frame();
            let segment = chart
                .frame_series_segments(0)
                .iter()
                .find(|segment| segment.series_id == Some(0))
                .map(|segment| segment.start..segment.end)
                .unwrap();
            flatten_bars(&frame.panes[0].main[segment])
        };
        // Cell numbers are aligned against the bid × ask divider; the stats table prints
        // centered, so the alignment separates the cluster from the table.
        let cell_texts = |prims: &[Prim]| {
            prims
                .iter()
                .filter_map(|primitive| match primitive {
                    Prim::Text {
                        x,
                        y,
                        text,
                        color,
                        align,
                        weight,
                        ..
                    } if *align != TextAlign::Center
                        && text.starts_with(|c: char| c.is_ascii_digit()) =>
                    {
                        Some((*x, *y, text.clone(), *color, *align, *weight))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let prims = footprint_prims(&mut chart);
        let texts = cell_texts(&prims);
        let printed = texts
            .iter()
            .map(|(_, _, text, _, align, _)| (text.as_str(), *align))
            .collect::<Vec<_>>();
        // Bids print right-aligned and asks left-aligned on either side of the divider.
        for expected in [
            ("10", TextAlign::Right),
            ("40", TextAlign::Left),
            ("50", TextAlign::Left),
        ] {
            assert!(printed.contains(&expected), "{printed:?}");
        }
        // A stacked imbalance takes the opaque stacked color and prints bold, legible glyphs.
        let (x, y, _, color, _, weight) = texts
            .iter()
            .find(|(_, _, text, ..)| text == "50")
            .unwrap()
            .clone();
        assert_eq!(weight, 700);
        let under = prims.iter().rev().find_map(|primitive| match primitive {
            Prim::Rect { rect, color }
                if (rect.x as f32) <= x + 1.0
                    && x + 1.0 < (rect.x + rect.w) as f32
                    && (rect.y as f32) <= y
                    && y < (rect.y + rect.h) as f32 =>
            {
                Some(*color)
            }
            _ => None,
        });
        assert_eq!(under, Some(stacked_ask.solid()));
        // Every number prints in the theme's `--text-primary`, on a stacked fill too.
        let (r, g, b) = aeris_charts_core::style::DARK_TEXT_PRIMARY_RGB;
        assert_eq!(color, Color::rgb(r, g, b));
        // Stacked rows keep their volume-proportional bar length, so a run never reads as one
        // tall block wider than the rows around it.
        let stacked_widths = prims
            .iter()
            .filter_map(|primitive| match primitive {
                // Wider than the candle body, which shares the ask color.
                Prim::Rect { rect, color } if *color == stacked_ask.solid() && rect.w > 5 => {
                    Some(rect.w)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(
            stacked_widths.windows(2).any(|pair| pair[0] != pair[1]),
            "{stacked_widths:?}"
        );
        // POC marks its row with yellow badges on both outer edges, never a full-row border.
        let poc = Color::rgb(DEFAULT_POC_RGB.0, DEFAULT_POC_RGB.1, DEFAULT_POC_RGB.2);
        let poc_badges = |prims: &[Prim]| {
            prims
                .iter()
                .filter_map(|primitive| match primitive {
                    Prim::Rect { rect, color } if *color == poc => Some(*rect),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let poc_outline = |prims: &[Prim]| {
            let badges = poc_badges(prims);
            let bordered = prims.iter().any(|primitive| {
                matches!(primitive, Prim::RoundRect { border_color, .. } if *border_color == poc)
            });
            badges.len() == 2 && badges.iter().all(|rect| rect.w <= 3) && !bordered
        };
        assert!(poc_outline(&prims), "{:?}", poc_badges(&prims));
        // A thin OHLC candle sits between the bid and ask columns: a 1px wick from high to low
        // centered on a 5px body from open to close, in the bar-direction color.
        let candle = prims
            .iter()
            .filter_map(|primitive| match primitive {
                Prim::Rect { rect, color } if *color == up => Some(*rect),
                _ => None,
            })
            .collect::<Vec<_>>();
        let wick = candle.iter().find(|rect| rect.w == 1).copied().unwrap();
        let body = candle.iter().find(|rect| rect.w == 5).copied().unwrap();
        assert_eq!(wick.x, body.x + 2, "{candle:?}");
        assert!(wick.h >= body.h && wick.y <= body.y, "{candle:?}");
        let bid_text_x = texts
            .iter()
            .filter(|(.., align, _)| *align == TextAlign::Right)
            .map(|(x, ..)| *x)
            .fold(f32::NEG_INFINITY, f32::max);
        let ask_text_x = texts
            .iter()
            .filter(|(.., align, _)| *align == TextAlign::Left)
            .map(|(x, ..)| *x)
            .fold(f32::INFINITY, f32::min);
        assert!(bid_text_x < body.x as f32 && (body.x + body.w) as f32 <= ask_text_x);
        // Bid histograms grow leftward from the candle and ask histograms rightward from it.
        let bid_bars = prims
            .iter()
            .filter_map(|primitive| match primitive {
                Prim::Rect { rect, color }
                    if color.a() == crate::frame::HISTOGRAM_ALPHA
                        && (color.r(), color.g(), color.b())
                            == (visual_bid.r(), visual_bid.g(), visual_bid.b()) =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(!bid_bars.is_empty());
        let bid_edge = bid_bars[0].x + bid_bars[0].w;
        assert!(bid_bars.iter().all(|rect| rect.x + rect.w == bid_edge));
        assert!(bid_edge < body.x, "{bid_bars:?} {body:?}");
        // The badges sit at the cluster's outer edges, clear of the candle and its wick.
        let badges = poc_badges(&prims);
        assert!(
            badges
                .iter()
                .all(|rect| rect.x + rect.w <= body.x || rect.x >= body.x + body.w),
            "{badges:?} {body:?}"
        );
        assert!(
            badges[0].x < body.x && badges[1].x > body.x + body.w,
            "{badges:?}"
        );
        // Each badge touches the outer end of its side's bar (inside it when the bar fills the
        // column), or sits just past the number when the number reaches farther than the bar; it
        // never floats in the empty part of the column.
        let poc_y = badges[0].y;
        let row_fills = prims
            .iter()
            .filter_map(|primitive| match primitive {
                Prim::Rect { rect, color }
                    if rect.y == poc_y && *color != poc && rect.x != body.x && rect.w > 1 =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let ask_bar = row_fills
            .iter()
            .find(|rect| rect.x >= body.x + body.w)
            .copied()
            .expect("the stacked ask POC row has a bar");
        let ask_end = ask_bar.x + ask_bar.w;
        assert!(
            badges[1].x <= ask_end && ask_end <= badges[1].x + badges[1].w,
            "{badges:?} {ask_bar:?}"
        );
        match row_fills.iter().find(|rect| rect.x + rect.w <= body.x) {
            Some(bid_bar) => assert!(
                badges[0].x + badges[0].w == bid_bar.x || badges[0].x == bid_bar.x,
                "{badges:?} {bid_bar:?}"
            ),
            // No bid bar: the badge sits just past the bid number, inside the column.
            None => assert!(
                body.x - (badges[0].x + badges[0].w) <= 16,
                "{badges:?} {body:?}"
            ),
        }

        chart.set_theme(crate::ChartTheme::Light);
        let (r, g, b) = aeris_charts_core::style::LIGHT_TEXT_PRIMARY_RGB;
        let light_foreground = Color::rgb(r, g, b);
        let prims = footprint_prims(&mut chart);
        let plain = cell_texts(&prims)
            .into_iter()
            .filter(|(.., weight)| *weight != 700)
            .map(|(_, _, _, color, ..)| color)
            .collect::<Vec<_>>();
        assert!(!plain.is_empty());
        assert!(plain.iter().all(|color| *color == light_foreground));
        assert!(poc_outline(&prims), "both themes share the warning POC");
        // Both themes share `--positive` and `--negative`: a softer 50% fill (`MARKET_VOLUME_ALPHA`)
        // inside a full-opacity 1 CSS px border with square corners and a 1 device px row gap.
        let (r, g, b) = aeris_charts_core::style::LIGHT_NEGATIVE_RGB;
        let light_sell = Color::rgba(r, g, b, crate::frame::HISTOGRAM_ALPHA);
        assert_eq!((r, g, b), (0xf7, 0x52, 0x5f));
        assert!(
            prims.iter().any(
                |primitive| matches!(primitive, Prim::Rect { color, .. } if *color == light_sell)
            ),
            "light sell bars use --negative fill"
        );
        // Every volume bar is a square translucent fill inside a full-opacity 1 CSS px border in
        // its own color, and rows leave a 1 device px gap.
        let frame = chart.build_frame();
        let segment = chart
            .frame_series_segments(0)
            .iter()
            .find(|segment| segment.series_id == Some(0))
            .map(|segment| segment.start..segment.end)
            .unwrap();
        let bars = frame.panes[0].main[segment]
            .iter()
            .filter_map(|primitive| match primitive {
                Prim::RoundRect {
                    y,
                    h,
                    radii,
                    fill,
                    border_width,
                    border_color,
                    ..
                } if fill.a() == crate::frame::HISTOGRAM_ALPHA => {
                    assert_eq!(*radii, [0.0; 4]);
                    assert_eq!(*border_width, 1.0);
                    assert_eq!(*border_color, fill.solid());
                    Some((*y as i32, *h as i32))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(!bars.is_empty());
        let mut tops = bars.iter().map(|(top, _)| *top).collect::<Vec<_>>();
        tops.sort_unstable();
        tops.dedup();
        assert!(tops.len() >= 2, "{bars:?}");
        for pair in tops.windows(2) {
            assert!(
                bars.iter()
                    .filter(|(top, _)| *top == pair[0])
                    .all(|(top, height)| top + height + 1 == pair[1]),
                "a 1 px gap to the next row: {bars:?}"
            );
        }

        chart.set_bar_spacing(20.0);
        let prims = footprint_prims(&mut chart);
        assert!(cell_texts(&prims).is_empty());
        assert!(poc_outline(&prims));
        // Without numbers the histogram spans the cells and carries the stacked signal.
        assert!(prims.iter().any(|primitive| {
            matches!(primitive, Prim::Rect { rect, color } if *color == stacked_ask.solid() && rect.w > 3)
        }));

        chart.set_bar_spacing(3.0);
        let prims = footprint_prims(&mut chart);
        assert!(cell_texts(&prims).is_empty());
        assert!(
            prims
                .iter()
                .any(|primitive| matches!(primitive, Prim::Rect { color, .. } if *color == poc))
        );
    }

    #[test]
    fn footprint_cell_variants_paint_distinct_geometry_from_one_tape() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let base = FootprintVisualOptions {
            font_size: 9.0,
            show_bar_summary: false,
            ..FootprintVisualOptions::default()
        };
        let aggregation = FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            bars: FootprintBarAggregation::Time {
                interval_micros: 60_000_000,
                anchor_micros: 0,
            },
            imbalance: FootprintImbalanceOptions {
                ratio: 3.0,
                minimum_volume: 20.0,
                consecutive_levels: 2,
            },
        };
        chart
            .configure_footprint_series(
                0,
                FootprintSeriesOptions {
                    aggregation,
                    visual: base.clone(),
                },
            )
            .unwrap();
        // Diagonally balanced but horizontally one-sided at 100 (bid only) and 102 (ask only).
        chart
            .set_footprint_trades(
                0,
                vec![
                    trade(1, 100.0, 30.0, AggressorSide::Sell),
                    trade(2, 101.0, 40.0, AggressorSide::Buy),
                    trade(3, 101.0, 30.0, AggressorSide::Sell),
                    trade(4, 102.0, 50.0, AggressorSide::Buy),
                ],
            )
            .unwrap();
        chart.time_scale.set_width(800.0);
        chart.fit_content();
        chart.set_bar_spacing(100.0);
        let stored = chart.footprint_bar(0, 0).unwrap();
        assert!(stored.levels.iter().all(|level| {
            !level.bid_imbalance
                && !level.ask_imbalance
                && !level.stacked_bid_imbalance
                && !level.stacked_ask_imbalance
        }));

        let mut paint = |mode: FootprintCellMode| -> Vec<Prim> {
            chart
                .apply_footprint_series_options(
                    0,
                    FootprintSeriesOptions {
                        aggregation,
                        visual: FootprintVisualOptions {
                            cell_mode: mode,
                            ..base.clone()
                        },
                    },
                )
                .unwrap();
            let frame = chart.build_frame();
            let segment = chart
                .frame_series_segments(0)
                .iter()
                .find(|segment| segment.series_id == Some(0))
                .map(|segment| segment.start..segment.end)
                .unwrap();
            flatten_bars(&frame.panes[0].main[segment])
        };
        let modes = [
            FootprintCellMode::VolumeProfile,
            FootprintCellMode::BidAskProfile,
            FootprintCellMode::DeltaProfile,
            FootprintCellMode::DeltaVolumeSplit,
            FootprintCellMode::BidAskBox,
            FootprintCellMode::VolumeBox,
        ];
        let painted = modes.map(&mut paint);
        for (left, left_prims) in painted.iter().enumerate() {
            for right_prims in &painted[left + 1..] {
                assert_ne!(
                    format!("{left_prims:?}"),
                    format!("{right_prims:?}"),
                    "{:?} must not alias another cell mode",
                    modes[left]
                );
            }
        }
        assert_eq!(chart.footprint_bar(0, 0).unwrap(), stored);

        let poc = base.poc_color.solid();
        let rects = |prims: &[Prim]| {
            prims
                .iter()
                .filter_map(|primitive| match primitive {
                    Prim::Rect { rect, color } => Some((*rect, *color)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let texts = |prims: &[Prim]| {
            prims
                .iter()
                .filter_map(|primitive| match primitive {
                    Prim::Text { text, align, .. } => Some((text.clone(), *align)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let has_text = |prims: &[Prim], wanted: &str, align: TextAlign| {
            texts(prims).contains(&(wanted.to_string(), align))
        };
        let same_rgb = |color: Color, base: Color| {
            (color.r(), color.g(), color.b()) == (base.r(), base.g(), base.b())
        };
        // Badged: the POC appears only as narrow edge badges. Filled: a POC-colored cell fill.
        let badge_count = |prims: &[Prim]| {
            rects(prims)
                .iter()
                .filter(|(rect, color)| *color == poc && rect.w <= 3)
                .count()
        };
        let outlined = |prims: &[Prim]| badge_count(prims) > 0;
        let filled = |prims: &[Prim]| {
            rects(prims)
                .iter()
                .any(|(rect, color)| *color == poc && rect.w > 3)
        };
        // Value fills of one hue, ignoring the candle (which is opaque).
        let hue_rects = |prims: &[Prim], hue: Color| {
            rects(prims)
                .into_iter()
                .filter(|(_, color)| same_rgb(*color, hue) && color.a() < u8::MAX)
                .map(|(rect, _)| rect)
                .collect::<Vec<_>>()
        };
        let [volume, bid_ask, delta, split, bid_ask_box, volume_box] = &painted;

        // Volume Profile: totals left-aligned on delta-tinted histograms; the POC row is filled.
        for total in ["30", "70", "50"] {
            assert!(
                has_text(volume, total, TextAlign::Left),
                "{:?}",
                texts(volume)
            );
        }
        assert!(filled(volume) && !outlined(volume));
        let sell_rows = hue_rects(volume, base.negative_delta_color);
        let buy_rows = hue_rects(volume, base.positive_delta_color);
        assert_eq!(
            (sell_rows.len(), buy_rows.len()),
            (1, 1),
            "{:?}",
            rects(volume)
        );
        assert_eq!(sell_rows[0].x, buy_rows[0].x, "one left baseline");
        assert!(sell_rows[0].w < buy_rows[0].w, "30 is shorter than 50");

        // Bid/Ask Profile: bids right of the left column, asks left of the right one; an empty
        // side prints 0; the POC row is outlined.
        for (text, align) in [
            ("30", TextAlign::Right),
            ("0", TextAlign::Right),
            ("40", TextAlign::Left),
            ("50", TextAlign::Left),
            ("0", TextAlign::Left),
        ] {
            assert!(has_text(bid_ask, text, align), "{:?}", texts(bid_ask));
        }
        assert!(badge_count(bid_ask) == 2 && !filled(bid_ask));

        // Delta Profile: signed deltas on sign-tinted histograms sized by |delta|.
        for value in ["-30", "10", "50"] {
            assert!(
                has_text(delta, value, TextAlign::Left),
                "{:?}",
                texts(delta)
            );
        }
        let mut positive = hue_rects(delta, base.positive_delta_color);
        positive.sort_by_key(|rect| rect.w);
        assert_eq!(positive.len(), 2);
        assert!(
            positive[0].w * 4 < positive[1].w * 2,
            "10 against 50: {positive:?}"
        );
        assert_eq!(
            badge_count(delta),
            1,
            "single-column modes badge the right edge"
        );

        // Delta / Volume split: delta on the left, total volume on the right.
        assert!(has_text(split, "-30", TextAlign::Right));
        assert!(has_text(split, "70", TextAlign::Left));
        assert_eq!(badge_count(split), 2);

        // Boxes: every value cell of a column spans the column; size is carried by the shade.
        let column_widths = |prims: &[Prim], hues: &[Color]| {
            let mut widths = hues
                .iter()
                .flat_map(|hue| hue_rects(prims, *hue))
                .map(|rect| (rect.x, rect.w))
                .collect::<Vec<_>>();
            widths.sort_unstable();
            widths.dedup();
            widths
        };
        assert_eq!(
            column_widths(bid_ask_box, &[base.bid_color, base.ask_color]).len(),
            2,
            "one box width per column"
        );
        assert!(has_text(bid_ask_box, "30", TextAlign::Right));
        assert!(has_text(bid_ask_box, "50", TextAlign::Left));
        assert_eq!(badge_count(bid_ask_box), 2);
        assert_eq!(
            column_widths(
                volume_box,
                &[base.positive_delta_color, base.negative_delta_color]
            )
            .len(),
            1
        );
        let box_alpha = |prims: &[Prim], hue: Color| {
            rects(prims)
                .into_iter()
                .filter(|(_, color)| same_rgb(*color, hue) && color.a() < u8::MAX)
                .map(|(_, color)| color.a())
                .collect::<Vec<_>>()
        };
        let buy_alphas = box_alpha(volume_box, base.positive_delta_color);
        let sell_alphas = box_alpha(volume_box, base.negative_delta_color);
        assert!(buy_alphas[0] > sell_alphas[0], "50 shades heavier than 30");
        assert!(filled(volume_box) && !outlined(volume_box));
    }

    #[test]
    fn ohlc_only_history_draws_placeholder_clusters_in_every_cell_mode() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        // Three OHLC-only minutes, then one minute that also has order flow.
        let times = [0.0, 60.0, 120.0, 180.0];
        chart
            .set_series_data(0, &times, &[100.0; 4], &[103.0; 4], &[99.0; 4], &[102.0; 4])
            .unwrap();
        chart.convert_series_kind(0, SeriesKind::Candlestick);
        let footprint = chart
            .add_footprint_series(FootprintSeriesOptions {
                aggregation: FootprintAggregationOptions {
                    tick_size: 1.0,
                    ticks_per_row: 1,
                    bars: FootprintBarAggregation::Time {
                        interval_micros: 60_000_000,
                        anchor_micros: 0,
                    },
                    ..FootprintAggregationOptions::default()
                },
                visual: FootprintVisualOptions {
                    font_size: 9.0,
                    ..FootprintVisualOptions::default()
                },
            })
            .unwrap();
        chart
            .set_footprint_trades(
                footprint,
                vec![
                    trade(180_000_001, 100.0, 8.0, AggressorSide::Sell),
                    trade(180_000_002, 100.0, 8.0, AggressorSide::Buy),
                    trade(180_000_003, 101.0, 9.0, AggressorSide::Buy),
                    trade(180_000_004, 101.0, 9.0, AggressorSide::Sell),
                ],
            )
            .unwrap();
        chart.set_series_visible(0, false);
        chart.time_scale.set_width(800.0);
        chart.fit_content();
        chart.set_bar_spacing(120.0);
        let footprint_prims = |chart: &mut ChartEngine| {
            let frame = chart.build_frame();
            let segment = chart
                .frame_series_segments(0)
                .iter()
                .find(|segment| segment.series_id == Some(footprint))
                .map(|segment| segment.start..segment.end)
                .unwrap();
            flatten_bars(&frame.panes[0].main[segment])
        };
        let count_text = |prims: &[Prim], wanted: &str| {
            prims
                .iter()
                .filter(|primitive| matches!(primitive, Prim::Text { text, .. } if text == wanted))
                .count()
        };
        let up = FootprintVisualOptions::default().ask_color.solid();
        let candle_rects = |prims: &[Prim]| {
            prims
                .iter()
                .filter(|primitive| matches!(primitive, Prim::Rect { color, .. } if *color == up))
                .count()
        };

        // Without a history source the OHLC-only minutes draw nothing.
        let prims = footprint_prims(&mut chart);
        assert_eq!(count_text(&prims, "—"), 0);
        assert_eq!(candle_rects(&prims), 2, "only the live cluster's candle");

        chart
            .set_footprint_history_series(footprint, Some(0))
            .unwrap();
        assert_eq!(chart.footprint_history_series(footprint), Some(0));
        let poc = FootprintVisualOptions::default().poc_color.solid();
        for mode in [
            FootprintCellMode::VolumeProfile,
            FootprintCellMode::BidAskProfile,
            FootprintCellMode::DeltaProfile,
            FootprintCellMode::DeltaVolumeSplit,
            FootprintCellMode::BidAskBox,
            FootprintCellMode::VolumeBox,
        ] {
            let mut options = chart.footprint_series_options(footprint).unwrap();
            options.visual.cell_mode = mode;
            chart
                .apply_footprint_series_options(footprint, options)
                .unwrap();
            let prims = footprint_prims(&mut chart);
            // Rows 99..=103 of each of the three history minutes print `-` in every column.
            let columns = if mode.is_dual_column() { 2 } else { 1 };
            assert_eq!(count_text(&prims, "—"), 3 * 5 * columns, "{mode:?}");
            assert_eq!(count_text(&prims, "Δ —"), 3, "{mode:?} summary");
            assert_eq!(
                candle_rects(&prims),
                4 * 2,
                "{mode:?}: every minute keeps its candle"
            );
            let dashes_muted = prims.iter().all(|primitive| match primitive {
                Prim::Text { text, color, .. } if text == "—" => {
                    color.a() == crate::frame::PLACEHOLDER_TEXT_ALPHA
                }
                _ => true,
            });
            assert!(dashes_muted, "{mode:?}");
            // Only the live cluster marks a POC.
            let poc_marks = prims
                .iter()
                .filter(|primitive| match primitive {
                    Prim::Rect { color, .. } => *color == poc,
                    Prim::RoundRect { border_color, .. } => *border_color == poc,
                    _ => false,
                })
                .count();
            let badges = if mode.is_dual_column() { 2 } else { 1 };
            assert_eq!(poc_marks, badges, "{mode:?}");

            // In profile modes, OHLC-only placeholder rows must have varied, narrower widths
            // matching real profile bars rather than giant uniform full-column slabs; box modes
            // stay full-width.
            let cell_rgb = match chart.surface_theme() {
                crate::ChartTheme::Light => aeris_charts_core::style::LIGHT_SURFACE_SECONDARY_RGB,
                crate::ChartTheme::Dark => aeris_charts_core::style::DARK_SURFACE_SECONDARY_RGB,
            };
            let placeholder_widths: Vec<i32> = prims
                .iter()
                .filter_map(|primitive| match primitive {
                    Prim::Rect { rect, color } if (color.r(), color.g(), color.b()) == cell_rgb => {
                        Some(rect.w)
                    }
                    _ => None,
                })
                .collect();
            assert!(!placeholder_widths.is_empty(), "{mode:?}: placeholder bars");
            let unique_widths: std::collections::BTreeSet<i32> =
                placeholder_widths.iter().copied().collect();
            let box_mode = matches!(
                mode,
                FootprintCellMode::BidAskBox | FootprintCellMode::VolumeBox
            );
            if box_mode {
                assert_eq!(
                    unique_widths.len(),
                    1,
                    "{mode:?}: box placeholders fill the full column width uniformly"
                );
            } else {
                assert!(
                    unique_widths.len() >= 3,
                    "{mode:?}: profile placeholders must vary in width, got {unique_widths:?}"
                );
                let max_expected_column = if mode.is_dual_column() { 44 } else { 96 };
                assert!(
                    *unique_widths.iter().max().unwrap() < max_expected_column,
                    "{mode:?}: profile placeholders must stay narrower than the full column, got {unique_widths:?}"
                );
            }
        }

        // Zoomed out, history minutes keep a candle and no POC marker.
        chart.set_bar_spacing(4.0);
        let prims = footprint_prims(&mut chart);
        assert_eq!(count_text(&prims, "—"), 0);
        assert_eq!(candle_rects(&prims), 8);

        // Removing the source ends the link.
        chart.remove_series(0);
        assert_eq!(chart.footprint_history_series(footprint), None);
        assert!(
            chart
                .set_footprint_history_series(footprint, Some(footprint))
                .is_err()
        );
    }

    #[test]
    fn empty_footprint_with_history_series_autoscales_and_draws_placeholders() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let times = [0.0, 60.0, 120.0, 180.0];
        let whitespace = [f64::NAN; 4];
        chart
            .set_series_data(
                0,
                &times,
                &whitespace,
                &whitespace,
                &whitespace,
                &whitespace,
            )
            .unwrap();
        chart.convert_series_kind(0, SeriesKind::Candlestick);

        let history = chart.add_series(SeriesKind::Candlestick);
        chart
            .set_series_data(
                history,
                &times,
                &[100.0; 4],
                &[103.0; 4],
                &[99.0; 4],
                &[102.0; 4],
            )
            .unwrap();
        chart.set_series_visible(history, false);
        chart.set_series_price_scale(history, crate::PriceScaleTarget::Overlay);

        let footprint = chart
            .add_footprint_series(FootprintSeriesOptions {
                aggregation: FootprintAggregationOptions {
                    tick_size: 1.0,
                    ticks_per_row: 1,
                    bars: FootprintBarAggregation::Time {
                        interval_micros: 60_000_000,
                        anchor_micros: 0,
                    },
                    ..FootprintAggregationOptions::default()
                },
                visual: FootprintVisualOptions {
                    font_size: 9.0,
                    ..FootprintVisualOptions::default()
                },
            })
            .unwrap();
        chart
            .set_footprint_history_series(footprint, Some(history))
            .unwrap();
        chart.time_scale.set_width(800.0);
        chart.fit_content();
        chart.set_bar_spacing(120.0);

        let frame = chart.build_frame();
        assert_eq!(chart.series_base_value(footprint, 0), Some(102.0));
        let (min, max) = chart
            .price_scale_visible_range_for(0, crate::PriceScaleTarget::Right)
            .expect("empty footprint with history autoscales the right price axis");
        assert!(min < 99.0 && max > 103.0, "unexpected range ({min}, {max})");
        let segment = chart
            .frame_series_segments(0)
            .iter()
            .find(|segment| segment.series_id == Some(footprint))
            .map(|segment| segment.start..segment.end)
            .expect("footprint draws placeholder clusters without own trades");
        assert!(!frame.panes[0].main[segment].is_empty());
    }

    #[test]
    fn footprint_histogram_rows_grow_with_volume_on_one_baseline() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let visual = FootprintVisualOptions {
            font_size: 9.0,
            ..FootprintVisualOptions::default()
        };
        let bid = visual.bid_color;
        chart
            .configure_footprint_series(
                0,
                FootprintSeriesOptions {
                    aggregation: FootprintAggregationOptions {
                        tick_size: 1.0,
                        ticks_per_row: 1,
                        bars: FootprintBarAggregation::Time {
                            interval_micros: 60_000_000,
                            anchor_micros: 0,
                        },
                        // Disable imbalance so raw volume heat is directly comparable.
                        imbalance: FootprintImbalanceOptions {
                            ratio: 3.0,
                            minimum_volume: 1_000_000.0,
                            consecutive_levels: 3,
                        },
                    },
                    visual,
                },
            )
            .unwrap();
        chart
            .set_footprint_trades(
                0,
                vec![
                    trade(1, 100.0, 5.0, AggressorSide::Sell),
                    trade(2, 101.0, 50.0, AggressorSide::Sell),
                    // POC settles here so the two compared rows keep raw profile bars.
                    trade(3, 102.0, 200.0, AggressorSide::Sell),
                ],
            )
            .unwrap();
        chart.time_scale.set_width(800.0);
        chart.fit_content();
        chart.set_bar_spacing(100.0);
        let frame = chart.build_frame();
        let segment = chart
            .frame_series_segments(0)
            .iter()
            .find(|segment| segment.series_id == Some(0))
            .unwrap();
        let prims = &flatten_bars(&frame.panes[0].main[segment.start..segment.end]);
        let histogram = prims
            .iter()
            .filter_map(|primitive| match primitive {
                Prim::Rect { rect, color }
                    if *color
                        == Color::rgba(
                            bid.r(),
                            bid.g(),
                            bid.b(),
                            crate::frame::HISTOGRAM_ALPHA,
                        ) =>
                {
                    Some((rect.x + rect.w, rect.w))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(histogram.len(), 3, "one sell-dominant row per level");
        assert!(
            histogram.iter().all(|(edge, _)| *edge == histogram[0].0),
            "bid rows share one baseline at the candle"
        );
        let mut widths = histogram.iter().map(|(_, w)| *w).collect::<Vec<_>>();
        widths.sort_unstable();
        widths.dedup();
        assert_eq!(widths.len(), 3, "rows grow with volume, got {widths:?}");
    }

    #[test]
    fn footprint_autoscale_caps_row_height_and_keeps_the_configured_font() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        chart
            .configure_footprint_series(
                0,
                FootprintSeriesOptions {
                    aggregation: FootprintAggregationOptions {
                        tick_size: 1.0,
                        ticks_per_row: 1,
                        bars: FootprintBarAggregation::Time {
                            interval_micros: 60_000_000,
                            anchor_micros: 0,
                        },
                        imbalance: FootprintImbalanceOptions {
                            ratio: 3.0,
                            minimum_volume: 1_000_000.0,
                            consecutive_levels: 3,
                        },
                    },
                    visual: FootprintVisualOptions {
                        font_size: 9.0,
                        ..FootprintVisualOptions::default()
                    },
                },
            )
            .unwrap();
        // Three levels across a tall pane would stretch rows far past the text; autoscale widens
        // the range so each row stays a compact print, and numbers keep the configured size.
        chart
            .set_footprint_trades(
                0,
                vec![
                    trade(1, 100.0, 5.0, AggressorSide::Sell),
                    trade(2, 101.0, 50.0, AggressorSide::Sell),
                    trade(3, 102.0, 200.0, AggressorSide::Sell),
                ],
            )
            .unwrap();
        chart.time_scale.set_width(800.0);
        chart.fit_content();
        chart.set_bar_spacing(100.0);
        let frame = chart.build_frame();
        let segment = chart
            .frame_series_segments(0)
            .iter()
            .find(|segment| segment.series_id == Some(0))
            .unwrap();
        let prims = &frame.panes[0].main[segment.start..segment.end];
        let sizes = prims
            .iter()
            .filter_map(|primitive| match primitive {
                Prim::Text { size, .. } => Some(*size),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(!sizes.is_empty());
        assert!(
            sizes.iter().all(|size| *size <= 9.0),
            "numbers must stay at the configured 9px, got {sizes:?}"
        );
        let scale = &chart.panes[0].price_scale;
        let row = (scale.price_to_coordinate(100.0, 100.0)
            - scale.price_to_coordinate(101.0, 100.0))
        .abs();
        assert!(
            (row - 9.0 * crate::frame::ROW_HEIGHT_CAP).abs() < 0.01,
            "autoscale caps the row at {} px, got {row}",
            9.0 * crate::frame::ROW_HEIGHT_CAP
        );

        // A manually scaled axis is the user's choice: the cap only shapes autoscale.
        chart.panes[0].price_scale.set_auto_scale(false);
        chart.panes[0].price_scale.set_price_range(Some(
            aeris_charts_core::model::price_range::PriceRange::new(99.5, 102.5),
        ));
        chart.build_frame();
        let scale = &chart.panes[0].price_scale;
        let manual = (scale.price_to_coordinate(100.0, 100.0)
            - scale.price_to_coordinate(101.0, 100.0))
        .abs();
        assert!(manual > row * 4.0, "{manual} vs {row}");
    }

    #[test]
    fn footprint_candle_spans_a_vast_range_with_bounded_primitives() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let visual = FootprintVisualOptions {
            show_bar_summary: false,
            ..FootprintVisualOptions::default()
        };
        let up = visual.ask_color.solid();
        chart
            .configure_footprint_series(
                0,
                FootprintSeriesOptions {
                    aggregation: FootprintAggregationOptions {
                        tick_size: 1.0,
                        ticks_per_row: 1,
                        ..FootprintAggregationOptions::default()
                    },
                    visual,
                },
            )
            .unwrap();
        // Two prints a hundred thousand rows apart: the candle spans the whole traded range in
        // two primitives, and only traded rows cost cells.
        chart
            .set_footprint_trades(
                0,
                vec![
                    trade(1, 100.0, 5.0, AggressorSide::Sell),
                    trade(2, 100_100.0, 5.0, AggressorSide::Buy),
                ],
            )
            .unwrap();
        chart.time_scale.set_width(800.0);
        chart.fit_content();
        chart.set_bar_spacing(100.0);
        chart.panes[0].price_scale.set_auto_scale(false);
        chart.panes[0].price_scale.set_price_range(Some(
            aeris_charts_core::model::price_range::PriceRange::new(90.0, 130.0),
        ));
        let frame = chart.build_frame();
        let segment = chart
            .frame_series_segments(0)
            .iter()
            .find(|segment| segment.series_id == Some(0))
            .unwrap();
        let prims = &frame.panes[0].main[segment.start..segment.end];
        let candle = prims
            .iter()
            .filter(|primitive| matches!(primitive, Prim::Rect { color, .. } if *color == up))
            .count();
        assert_eq!(candle, 2, "wick and body");
        assert!(prims.len() < 16, "{} primitives", prims.len());
    }

    #[test]
    fn dense_footprint_rows_shrink_numbers_to_a_floor_before_dropping_them() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let visual = FootprintVisualOptions {
            show_bar_summary: false,
            ..FootprintVisualOptions::default()
        };
        let font = visual.font_size;
        chart
            .configure_footprint_series(
                0,
                FootprintSeriesOptions {
                    aggregation: FootprintAggregationOptions {
                        tick_size: 1.0,
                        ticks_per_row: 1,
                        bars: FootprintBarAggregation::Time {
                            interval_micros: 60_000_000,
                            anchor_micros: 0,
                        },
                        ..FootprintAggregationOptions::default()
                    },
                    visual,
                },
            )
            .unwrap();
        let tape = (0..80)
            .map(|index| {
                let side = if index % 2 == 0 {
                    AggressorSide::Sell
                } else {
                    AggressorSide::Buy
                };
                trade(index + 1, 100.0 + (index / 2) as f64, 40.0, side)
            })
            .collect();
        chart.set_footprint_trades(0, tape).unwrap();
        chart.time_scale.set_width(800.0);
        chart.fit_content();
        chart.set_bar_spacing(100.0);
        chart.build_frame();
        chart.panes[0].price_scale.set_auto_scale(false);
        let row_px = |chart: &ChartEngine| {
            let scale = &chart.panes[0].price_scale;
            (scale.price_to_coordinate(110.0, 100.0) - scale.price_to_coordinate(111.0, 100.0))
                .abs()
        };
        let mut text_at_row = |target: f64| {
            // The mapping is linear, so one measured correction lands on the target row height.
            let mut span = 60.0;
            for _ in 0..2 {
                chart.panes[0].price_scale.set_price_range(Some(
                    aeris_charts_core::model::price_range::PriceRange::new(99.0, 99.0 + span),
                ));
                chart.build_frame();
                span *= row_px(&chart) / target;
            }
            let frame = chart.build_frame();
            let row = row_px(&chart);
            let segment = chart
                .frame_series_segments(0)
                .iter()
                .find(|segment| segment.series_id == Some(0))
                .unwrap();
            let sizes = frame.panes[0].main[segment.start..segment.end]
                .iter()
                .filter_map(|primitive| match primitive {
                    Prim::Text { size, .. } => Some(f64::from(*size)),
                    _ => None,
                })
                .collect::<Vec<_>>();
            (row, sizes)
        };

        let (_, roomy) = text_at_row(20.0);
        assert_eq!(roomy.len(), 80, "every bid and ask prints");
        assert!(
            roomy.iter().all(|size| (*size - font).abs() < 1e-3),
            "{roomy:?}"
        );

        let (row, dense) = text_at_row(11.0);
        // Fitted sizes are whole device px, so panning through autoscale reuses text rasters.
        let expected = ((row - crate::frame::DETAIL_ROW_PADDING) / 1.05).floor();
        assert!(expected < font && expected >= 8.0, "{expected}");
        assert_eq!(dense.len(), 80, "dense rows still print every number");
        assert!(
            dense.iter().all(|size| (*size - expected).abs() < 0.01),
            "{dense:?} vs {expected}"
        );

        let (_, crowded) = text_at_row(9.0);
        assert_eq!(
            crowded,
            vec![8.0, 8.0],
            "rows under the floor keep only the POC row's bid and ask, at the floor size"
        );

        let (_, flat) = text_at_row(6.0);
        assert!(flat.is_empty(), "rows under the POC floor draw cells only");
    }

    /// One bar of 40 one-tick rows alternating sells and buys, every level `volume` per side
    /// except `odd_level`, which trades `odd_volume`, on a fixed price range of `span`.
    fn footprint_text_fixture(
        visual: FootprintVisualOptions,
        ticks_per_row: u32,
        odd: Option<(usize, f64)>,
    ) -> ChartEngine {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        chart
            .configure_footprint_series(
                0,
                FootprintSeriesOptions {
                    aggregation: FootprintAggregationOptions {
                        tick_size: 1.0,
                        ticks_per_row,
                        bars: FootprintBarAggregation::Time {
                            interval_micros: 60_000_000,
                            anchor_micros: 0,
                        },
                        ..FootprintAggregationOptions::default()
                    },
                    visual,
                },
            )
            .unwrap();
        let tape = (0..80)
            .map(|index| {
                let side = if index % 2 == 0 {
                    AggressorSide::Sell
                } else {
                    AggressorSide::Buy
                };
                let level = (index / 2) as usize;
                let volume = match odd {
                    Some((odd_level, odd_volume)) if odd_level == level => odd_volume,
                    _ => 40.0,
                };
                trade(index + 1, 100.0 + level as f64, volume, side)
            })
            .collect();
        chart.set_footprint_trades(0, tape).unwrap();
        chart.time_scale.set_width(800.0);
        chart.fit_content();
        chart.set_bar_spacing(100.0);
        chart.build_frame();
        chart.panes[0].price_scale.set_auto_scale(false);
        chart
    }

    fn footprint_texts(chart: &mut ChartEngine, span: f64) -> Vec<String> {
        chart.panes[0].price_scale.set_price_range(Some(
            aeris_charts_core::model::price_range::PriceRange::new(99.0, 99.0 + span),
        ));
        let frame = chart.build_frame();
        let segment = chart
            .frame_series_segments(0)
            .iter()
            .find(|segment| segment.series_id == Some(0))
            .unwrap();
        frame.panes[0].main[segment.start..segment.end]
            .iter()
            .filter_map(|primitive| match primitive {
                Prim::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn bar_summaries_follow_the_cluster_width_not_the_row_height() {
        let mut chart = footprint_text_fixture(FootprintVisualOptions::default(), 1, None);
        // 40 rows over a ~460 px pane: about 4 px rows, far below any cell text.
        let texts = footprint_texts(&mut chart, 120.0);
        assert!(
            texts.iter().any(|text| text.starts_with("Δ "))
                && texts.iter().any(|text| text.starts_with("V ")),
            "{texts:?}"
        );
        assert!(
            texts
                .iter()
                .all(|text| text.starts_with("Δ ") || text.starts_with("V ")),
            "only the summary prints: {texts:?}"
        );
    }

    #[test]
    fn one_tiny_fractional_size_no_longer_blanks_every_cell_number() {
        // "0.0035" is the widest regular label; at this spacing it does not fit a column at the
        // minimum font, which used to drop every number of the frame.
        let visual = FootprintVisualOptions {
            show_bar_summary: false,
            ..FootprintVisualOptions::default()
        };
        let mut chart = footprint_text_fixture(visual, 1, Some((3, 0.0035)));
        chart.set_bar_spacing(76.0);
        let texts = footprint_texts(&mut chart, 28.0);
        assert_eq!(texts.len(), 80, "every bid and ask prints: {texts:?}");
        assert!(texts.iter().any(|text| text == "<.01"), "{texts:?}");
        assert!(texts.iter().any(|text| text == "40"), "{texts:?}");
    }

    #[test]
    fn automatic_rows_hold_their_size_while_autoscale_drifts_across_a_boundary() {
        let visual = FootprintVisualOptions {
            show_bar_summary: false,
            ..FootprintVisualOptions::default()
        };
        let mut chart = footprint_text_fixture(visual, 1, None);
        chart
            .series_entry_mut(0)
            .and_then(|series| series.footprint.as_mut())
            .unwrap()
            .visual
            .adaptive_rows = true;
        let merge = |chart: &ChartEngine| {
            chart
                .series_entry(0)
                .and_then(|series| series.footprint.as_ref())
                .and_then(|state| state.row_merge.get())
                .unwrap()
                .merge
        };
        // Pick a span whose rows sit just under the boundary between 2 and 1 ticks per row.
        let minimum = FootprintVisualOptions::default().font_size * 1.05 + 2.0;
        let row_px = |chart: &ChartEngine| {
            let scale = &chart.panes[0].price_scale;
            (scale.price_to_coordinate(110.0, 100.0) - scale.price_to_coordinate(111.0, 100.0))
                .abs()
        };
        footprint_texts(&mut chart, 40.0);
        let per_price = row_px(&chart) * 40.0;
        let below = per_price / (minimum * 0.98);
        let above = per_price / (minimum * 1.04);
        footprint_texts(&mut chart, below);
        assert_eq!(merge(&chart), 2, "rows just under the minimum merge");
        for step in 0..12 {
            footprint_texts(&mut chart, if step % 2 == 0 { above } else { below });
            assert_eq!(
                merge(&chart),
                2,
                "step {step}: drift inside the deadband keeps the rows"
            );
        }
        let clear = per_price / (minimum + crate::footprint::ROW_MERGE_DEADBAND_PX + 0.5);
        footprint_texts(&mut chart, clear);
        assert_eq!(merge(&chart), 1, "a row clear of the deadband steps finer");
    }
    #[test]
    fn footprint_cells_sit_on_the_theme_tile_and_text_paints_last() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        chart
            .configure_footprint_series(
                0,
                FootprintSeriesOptions {
                    aggregation: FootprintAggregationOptions {
                        tick_size: 1.0,
                        ticks_per_row: 1,
                        bars: FootprintBarAggregation::Time {
                            interval_micros: 60_000_000,
                            anchor_micros: 0,
                        },
                        ..FootprintAggregationOptions::default()
                    },
                    visual: FootprintVisualOptions {
                        font_size: 9.0,
                        cell_mode: FootprintCellMode::BidAskBox,
                        ..FootprintVisualOptions::default()
                    },
                },
            )
            .unwrap();
        // Every row prints on one side only, so each row has one empty box.
        chart
            .set_footprint_trades(
                0,
                vec![
                    trade(1, 100.0, 30.0, AggressorSide::Sell),
                    trade(2, 101.0, 90.0, AggressorSide::Buy),
                    trade(3, 102.0, 12.0, AggressorSide::Sell),
                    trade(60_000_000, 101.0, 10.0, AggressorSide::Buy),
                    trade(70_000_000, 102.0, 40.0, AggressorSide::Sell),
                ],
            )
            .unwrap();
        chart.time_scale.set_width(800.0);
        chart.fit_content();
        chart.set_bar_spacing(100.0);
        let frame = chart.build_frame();
        let segment = chart
            .frame_series_segments(0)
            .iter()
            .find(|segment| segment.series_id == Some(0))
            .unwrap();
        let prims = &frame.panes[0].main[segment.start..segment.end];
        let (r, g, b) = aeris_charts_core::style::DARK_SURFACE_SECONDARY_RGB;
        let tiles = prims
            .iter()
            .filter(|primitive| {
                matches!(primitive, Prim::Rect { color, .. } if *color == Color::rgb(r, g, b))
            })
            .count();
        assert_eq!(tiles, 5, "one neutral tile per empty bid or ask box");
        let first_text = prims
            .iter()
            .position(|primitive| matches!(primitive, Prim::Text { .. }))
            .expect("numbers print");
        assert!(
            prims[first_text..]
                .iter()
                .all(|primitive| matches!(primitive, Prim::Text { .. })),
            "text is one trailing layer so batching executors draw it in one call"
        );
        assert!(
            !prims[..first_text]
                .iter()
                .skip_while(|primitive| matches!(primitive, Prim::Rect { .. }))
                .any(|primitive| matches!(primitive, Prim::Rect { .. })),
            "fills precede outlines"
        );

        let count_tiles = |chart: &mut ChartEngine, tile: Color| {
            let frame = chart.build_frame();
            let segment = chart
                .frame_series_segments(0)
                .iter()
                .find(|segment| segment.series_id == Some(0))
                .unwrap();
            frame.panes[0].main[segment.start..segment.end]
                .iter()
                .filter(|primitive| matches!(primitive, Prim::Rect { color, .. } if *color == tile))
                .count()
        };
        chart.set_theme(crate::ChartTheme::Light);
        let (r, g, b) = aeris_charts_core::style::LIGHT_SURFACE_SECONDARY_RGB;
        assert_eq!(
            count_tiles(&mut chart, Color::rgb(r, g, b)),
            5,
            "light cells sit on the raised surface"
        );
        let mut options = chart.footprint_series_options(0).unwrap();
        let custom = Color::rgb(10, 20, 30);
        options.visual.cell_color = Some(custom);
        chart.apply_footprint_series_options(0, options).unwrap();
        assert_eq!(
            count_tiles(&mut chart, custom),
            5,
            "an explicit cell color replaces the theme surface"
        );
    }

    #[test]
    fn footprint_bar_summary_prints_delta_and_volume_under_each_cluster() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let visual = FootprintVisualOptions {
            font_size: 9.0,
            ..FootprintVisualOptions::default()
        };
        let (buy, sell) = (visual.positive_delta_color, visual.negative_delta_color);
        let aggregation = FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            bars: FootprintBarAggregation::Time {
                interval_micros: 60_000_000,
                anchor_micros: 0,
            },
            ..FootprintAggregationOptions::default()
        };
        chart
            .configure_footprint_series(
                0,
                FootprintSeriesOptions {
                    aggregation,
                    visual: visual.clone(),
                },
            )
            .unwrap();
        // Delta +60 on 120 traded, then delta -30 on 50 traded.
        chart
            .set_footprint_trades(
                0,
                vec![
                    trade(1, 100.0, 30.0, AggressorSide::Sell),
                    trade(2, 101.0, 90.0, AggressorSide::Buy),
                    trade(60_000_000, 101.0, 10.0, AggressorSide::Buy),
                    trade(70_000_000, 102.0, 40.0, AggressorSide::Sell),
                ],
            )
            .unwrap();
        chart.time_scale.set_width(800.0);
        chart.fit_content();
        chart.set_bar_spacing(100.0);
        let frame = chart.build_frame();
        let pane_bottom = chart.panes[0].top + chart.panes[0].height;
        let reserve = crate::frame::footprint_summary_height(&visual, chart.panes[0].height);
        assert!(reserve > 0.0);
        assert_eq!(
            chart.panes[0].marker_margin_below, reserve,
            "autoscale keeps the lowest summary on screen"
        );
        let segment = chart
            .frame_series_segments(0)
            .iter()
            .find(|segment| segment.series_id == Some(0))
            .unwrap();
        let prims = &frame.panes[0].main[segment.start..segment.end];
        let find = |wanted: &str| {
            prims
                .iter()
                .find_map(|primitive| match primitive {
                    Prim::Text {
                        x,
                        y,
                        text,
                        color,
                        size,
                        weight,
                        ..
                    } if text == wanted => {
                        Some((f64::from(*x), f64::from(*y), *color, *size, *weight))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{wanted} is missing"))
        };
        for (delta, volume, sign) in [("Δ 60", "V 120", buy), ("Δ -30", "V 50", sell)] {
            let (delta_x, delta_y, delta_color, size, weight) = find(delta);
            let (volume_x, volume_y, _, _, volume_weight) = find(volume);
            assert_eq!(delta_color, sign.solid());
            assert_eq!((weight, volume_weight), (700, 500));
            assert!((volume_x - delta_x).abs() < 0.5 && volume_y > delta_y);
            let cluster_bottom = prims
                .iter()
                .filter_map(|primitive| match primitive {
                    Prim::Rect { rect, .. } if (f64::from(rect.x) - delta_x).abs() < 50.0 => {
                        Some(f64::from(rect.y + rect.h))
                    }
                    _ => None,
                })
                .fold(f64::NEG_INFINITY, f64::max);
            assert!(cluster_bottom.is_finite());
            assert!(
                delta_y - f64::from(size) / 2.0 >= cluster_bottom,
                "{delta} sits under its cluster: {delta_y} vs {cluster_bottom}"
            );
            assert!(volume_y + f64::from(size) / 2.0 <= pane_bottom);
        }

        // Zoomed past the numbers, the summary goes with them.
        chart.set_bar_spacing(4.0);
        let frame = chart.build_frame();
        assert!(!frame.panes[0].main.iter().any(
            |primitive| matches!(primitive, Prim::Text { text, .. } if text.starts_with('Δ'))
        ));

        chart
            .apply_footprint_series_options(
                0,
                FootprintSeriesOptions {
                    aggregation,
                    visual: FootprintVisualOptions {
                        show_bar_summary: false,
                        ..visual
                    },
                },
            )
            .unwrap();
        chart.set_bar_spacing(100.0);
        let frame = chart.build_frame();
        assert!(!frame.panes[0].main.iter().any(
            |primitive| matches!(primitive, Prim::Text { text, .. } if text.starts_with('Δ'))
        ));
        assert_eq!(chart.panes[0].marker_margin_below, 0.0);
    }

    #[test]
    fn footprint_single_imbalance_highlights_without_stack() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let visual = FootprintVisualOptions {
            font_size: 9.0,
            show_bar_summary: false,
            ..FootprintVisualOptions::default()
        };
        let stacked_ask = visual.stacked_ask_color;
        let single = Color::rgba(
            stacked_ask.r(),
            stacked_ask.g(),
            stacked_ask.b(),
            crate::frame::SINGLE_IMBALANCE_ALPHA,
        );
        chart
            .configure_footprint_series(
                0,
                FootprintSeriesOptions {
                    aggregation: FootprintAggregationOptions {
                        tick_size: 1.0,
                        ticks_per_row: 1,
                        bars: FootprintBarAggregation::Time {
                            interval_micros: 60_000_000,
                            anchor_micros: 0,
                        },
                        imbalance: FootprintImbalanceOptions {
                            ratio: 3.0,
                            minimum_volume: 20.0,
                            consecutive_levels: 3,
                        },
                    },
                    visual,
                },
            )
            .unwrap();
        chart
            .set_footprint_trades(
                0,
                vec![
                    trade(1, 100.0, 30.0, AggressorSide::Sell),
                    trade(2, 101.0, 100.0, AggressorSide::Buy),
                    trade(3, 102.0, 5.0, AggressorSide::Buy),
                ],
            )
            .unwrap();
        chart.time_scale.set_width(800.0);
        chart.fit_content();
        chart.set_bar_spacing(100.0);
        let frame = chart.build_frame();
        let segment = chart
            .frame_series_segments(0)
            .iter()
            .find(|segment| segment.series_id == Some(0))
            .unwrap();
        let prims = &flatten_bars(&frame.panes[0].main[segment.start..segment.end]);
        assert!(
            prims
                .iter()
                .any(|primitive| matches!(primitive, Prim::Rect { color, .. } if *color == single)),
            "a lone diagonal imbalance must still highlight its cell"
        );
        assert!(
            !prims.iter().any(
                // The 5px candle body shares the up color; only cells count here.
                |primitive| matches!(primitive, Prim::Rect { rect, color }
                    if *color == stacked_ask.solid() && rect.w > 5)
            ),
            "a run shorter than the stacked threshold must not use the stacked treatment"
        );
    }

    #[test]
    fn footprint_style_options_restyle_cells_without_changing_the_bars() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        chart
            .configure_footprint_series(
                0,
                FootprintSeriesOptions {
                    aggregation: FootprintAggregationOptions {
                        tick_size: 1.0,
                        ticks_per_row: 1,
                        bars: FootprintBarAggregation::Time {
                            interval_micros: 60_000_000,
                            anchor_micros: 0,
                        },
                        imbalance: FootprintImbalanceOptions {
                            ratio: 3.0,
                            minimum_volume: 20.0,
                            consecutive_levels: 3,
                        },
                    },
                    visual: FootprintVisualOptions {
                        font_size: 9.0,
                        ..FootprintVisualOptions::default()
                    },
                },
            )
            .unwrap();
        // Ask 100 at 101 over bid 30 at 100 is a single diagonal imbalance; the bar closes up.
        // The tick rule classifies later prints, so only the opening print stays unclassified.
        chart
            .set_footprint_trades(
                0,
                vec![
                    trade(1, 100.0, 10.0, AggressorSide::Unknown),
                    trade(2, 100.0, 30.0, AggressorSide::Sell),
                    trade(3, 101.0, 100.0, AggressorSide::Buy),
                    trade(4, 102.0, 5.0, AggressorSide::Buy),
                ],
            )
            .unwrap();
        chart.time_scale.set_width(800.0);
        chart.fit_content();
        chart.set_bar_spacing(100.0);
        let bars = chart.footprint_bars(0).unwrap().to_vec();
        let frame_prims = |chart: &mut ChartEngine| {
            let frame = chart.build_frame();
            let segment = chart
                .frame_series_segments(0)
                .iter()
                .find(|segment| segment.series_id == Some(0))
                .unwrap();
            flatten_bars(&frame.panes[0].main[segment.start..segment.end])
        };
        let restyle = |chart: &mut ChartEngine, edit: &dyn Fn(&mut FootprintVisualOptions)| {
            let mut options = chart.footprint_series_options(0).unwrap();
            edit(&mut options.visual);
            chart.apply_footprint_series_options(0, options)
        };
        let defaults = FootprintVisualOptions::default();
        let (ask, stacked_ask) = (defaults.ask_color, defaults.stacked_ask_color);
        let red = Color::rgb(220, 0, 0);
        let blue = Color::rgb(0, 0, 220);
        restyle(&mut chart, &|visual| {
            visual.histogram_opacity = 0.4;
            visual.imbalance_opacity = 0.8;
            visual.range_up_color = Some(red);
            visual.summary_text_color = Some(blue);
            visual.text_weight = 400;
            visual.strong_text_weight = 800;
            visual.font_family = Some("Mono".to_string());
            visual.poc_width = 3.0;
        })
        .unwrap();
        let prims = frame_prims(&mut chart);
        let rect_colors = prims
            .iter()
            .filter_map(|primitive| match primitive {
                Prim::Rect { rect, color } => Some((rect.w, *color)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(
            rect_colors.contains(&(5, red)),
            "the up candle takes range_up_color"
        );
        assert!(
            rect_colors
                .iter()
                .any(|(_, color)| *color == Color::rgba(ask.r(), ask.g(), ask.b(), 102)),
            "the histogram takes histogram_opacity"
        );
        assert!(
            rect_colors.iter().any(|(_, color)| *color
                == Color::rgba(stacked_ask.r(), stacked_ask.g(), stacked_ask.b(), 204)),
            "a single imbalance tint takes imbalance_opacity"
        );
        assert!(
            prims.iter().any(|primitive| matches!(primitive,
            Prim::Rect { rect, color } if *color == defaults.poc_color.solid() && rect.w == 5)),
            "poc_width 3 widens the 3 px badges by 2 px"
        );
        let texts = prims
            .iter()
            .filter_map(|primitive| match primitive {
                Prim::Text {
                    text,
                    color,
                    family,
                    weight,
                    ..
                } => Some((text.as_str(), *color, family.as_str(), *weight)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(texts.iter().all(|(.., family, _)| *family == "Mono"));
        assert!(
            texts
                .iter()
                .any(|(text, _, _, weight)| *text == "100" && *weight == 800),
            "the imbalanced ask prints in strong_text_weight"
        );
        assert!(
            texts
                .iter()
                .any(|(text, _, _, weight)| *text == "30" && *weight == 400)
        );
        assert!(
            texts
                .iter()
                .any(|(text, color, _, weight)| text.starts_with("V ")
                    && *color == blue
                    && *weight == 400),
            "the summary volume line takes summary_text_color and text_weight"
        );
        assert!(
            texts
                .iter()
                .any(|(text, _, _, weight)| text.starts_with('Δ') && *weight == 800)
        );

        // Volume rows take the delta hue at histogram_opacity; the POC row takes poc_color.
        restyle(&mut chart, &|visual| {
            visual.cell_mode = FootprintCellMode::VolumeProfile;
            visual.poc_color = blue;
        })
        .unwrap();
        let sell = defaults.negative_delta_color;
        let prims = frame_prims(&mut chart);
        assert!(prims.iter().any(|primitive| matches!(primitive,
            Prim::Rect { color, .. } if *color == blue)));
        assert!(prims.iter().any(|primitive| matches!(primitive,
            Prim::Rect { color, .. } if *color == Color::rgba(sell.r(), sell.g(), sell.b(), 102))));

        restyle(&mut chart, &|visual| {
            visual.cell_mode = FootprintCellMode::BidAskProfile;
            visual.show_poc = false;
            visual.show_imbalances = false;
            visual.show_range_strip = false;
        })
        .unwrap();
        let prims = frame_prims(&mut chart);
        assert!(
            !prims
                .iter()
                .any(|primitive| matches!(primitive, Prim::RoundRect { .. }))
        );
        assert!(!prims.iter().any(|primitive| matches!(primitive,
            Prim::Rect { color, .. } if *color == red
                || (color.solid() == stacked_ask.solid() && color.a() == 204))));
        assert!(
            prims.iter().any(|primitive| matches!(primitive,
                Prim::Text { text, weight, .. } if text == "100" && *weight == 400)),
            "hidden imbalances print in the regular weight"
        );
        assert_eq!(
            chart.footprint_bars(0).unwrap(),
            bars.as_slice(),
            "style never rewrites the stored bars"
        );

        for invalid in [
            &(|visual: &mut FootprintVisualOptions| visual.histogram_opacity = 1.5)
                as &dyn Fn(&mut FootprintVisualOptions),
            &|visual| visual.imbalance_opacity = f64::NAN,
            &|visual| visual.text_weight = 50,
            &|visual| visual.strong_text_weight = 1000,
            &|visual| visual.poc_width = 0.5,
            &|visual| visual.font_family = Some("  ".to_string()),
        ] {
            assert_eq!(
                restyle(&mut chart, invalid),
                Err(FootprintError::InvalidVisualOptions)
            );
        }
    }

    #[test]
    fn live_batch_updates_many_ticks_with_one_projection_generation() {
        let mut chart = ChartEngine::new(600.0, 400.0, 1.0);
        chart
            .configure_footprint_series(
                0,
                FootprintSeriesOptions {
                    aggregation: FootprintAggregationOptions {
                        tick_size: 1.0,
                        ticks_per_row: 1,
                        ..FootprintAggregationOptions::default()
                    },
                    visual: FootprintVisualOptions::default(),
                },
            )
            .unwrap();
        chart
            .set_footprint_trades(0, vec![trade(1, 100.0, 1.0, AggressorSide::Buy)])
            .unwrap();
        let update = chart
            .update_footprint_trades(
                0,
                vec![
                    trade(2, 101.0, 2.0, AggressorSide::Buy),
                    trade(60_000_001, 102.0, 3.0, AggressorSide::Sell),
                    trade(60_000_002, 101.0, 4.0, AggressorSide::Buy),
                ],
            )
            .unwrap();
        assert_eq!(update, FootprintUpdateKind::Tip);
        assert_eq!(chart.data_layer().series_data(0).unwrap().0.len(), 2);
        assert_eq!(chart.footprint_bars(0).unwrap().len(), 2);
        assert_eq!(chart.footprint_work_stats(0).unwrap().incremental_ticks, 3);

        let update = chart
            .update_footprint_trades(
                0,
                vec![
                    trade(3, 100.0, 5.0, AggressorSide::Sell),
                    trade(60_000_003, 102.0, 1.0, AggressorSide::Buy),
                ],
            )
            .unwrap();
        assert_eq!(update, FootprintUpdateKind::Historical);
        assert_eq!(chart.footprint_bars(0).unwrap()[0].delta, -2.0);
    }

    #[test]
    fn retention_evicts_tape_and_bars_together_without_losing_session_delta_seed() {
        let mut chart = ChartEngine::new(600.0, 400.0, 1.0);
        chart
            .configure_footprint_series(
                0,
                FootprintSeriesOptions {
                    aggregation: FootprintAggregationOptions {
                        tick_size: 1.0,
                        ticks_per_row: 1,
                        ..FootprintAggregationOptions::default()
                    },
                    visual: FootprintVisualOptions::default(),
                },
            )
            .unwrap();
        chart
            .set_footprint_trades(
                0,
                vec![
                    trade(1, 100.0, 10.0, AggressorSide::Buy),
                    trade(60_000_001, 101.0, 5.0, AggressorSide::Sell),
                    trade(120_000_001, 102.0, 2.0, AggressorSide::Buy),
                ],
            )
            .unwrap();
        assert!(chart.set_series_max_points(0, Some(2)));
        let bars = chart.footprint_bars(0).unwrap();
        assert_eq!(bars.len(), 2);
        assert_eq!((bars[0].session_delta, bars[1].session_delta), (5.0, 7.0));
        assert_eq!(
            chart
                .trade_stream(
                    chart
                        .series_entry(0)
                        .unwrap()
                        .footprint
                        .as_ref()
                        .unwrap()
                        .trade_stream_id,
                )
                .unwrap()
                .trades()
                .len(),
            2
        );

        assert_eq!(
            chart
                .update_footprint_trade(0, trade(60_000_002, 101.0, 1.0, AggressorSide::Buy),)
                .unwrap(),
            FootprintUpdateKind::Historical
        );
        let bars = chart.footprint_bars(0).unwrap();
        assert_eq!((bars[0].session_delta, bars[1].session_delta), (6.0, 8.0));
        assert_eq!(chart.data_layer().series_data(0).unwrap().0.len(), 2);
    }

    #[test]
    fn sealed_history_stays_within_the_memory_budget() {
        let mut aggregator = FootprintAggregator::new(late_test_options()).unwrap();
        aggregator.set_trades(late_test_tape(20_000)).unwrap();
        aggregator.seal_bars(aggregator.bars().len() - 1);
        let total = aggregator.capacity_bytes();
        assert_eq!(aggregator.bars_within_history_budget(5, total), None);
        let keep = aggregator
            .bars_within_history_budget(5, total / 2)
            .expect("over budget");
        let target = total / 2 - total / 2 / crate::CAP_TRIM_MARGIN_DIVISOR;
        aggregator.evict_sealed_bars(aggregator.bars().len() - keep);
        assert!(aggregator.capacity_bytes() <= target);
        assert_eq!(aggregator.bars().len(), keep);
    }

    #[test]
    fn replay_inside_sealed_history_reveals_bars_by_their_close() {
        let mut aggregator = FootprintAggregator::new(late_test_options()).unwrap();
        aggregator.set_trades(late_test_tape(2_000)).unwrap();
        let original = aggregator.bars().to_vec();
        aggregator.seal_bars(100);
        let clock = original[50].end_timestamp_micros;
        aggregator.set_replay_clock_micros(Some(clock)).unwrap();
        assert_eq!(aggregator.bars(), &original[..51]);
        assert_eq!(aggregator.trades().len(), 0);
        // Retention never evicts history the replay clock hides.
        assert_eq!(aggregator.bars_within_history_budget(1, 0), None);
        let inside_raw = original[150].end_timestamp_micros;
        aggregator
            .set_replay_clock_micros(Some(inside_raw))
            .unwrap();
        assert_eq!(aggregator.bars(), &original[..151]);
        aggregator.set_replay_clock_micros(None).unwrap();
        assert_eq!(aggregator.bars(), original.as_slice());
    }

    /// `late_test_tape` without unknown aggressors, so classification never depends on
    /// trades outside a page.
    fn classified_tape(count: i64) -> Vec<FootprintTrade> {
        late_test_tape(count)
            .into_iter()
            .map(|mut print| {
                if print.aggressor == AggressorSide::Unknown {
                    print.aggressor = AggressorSide::Buy;
                }
                print
            })
            .collect()
    }

    #[test]
    fn row_and_imbalance_changes_regroup_sealed_history_in_place() {
        let tape = classified_tape(3_000);
        let mut live = FootprintAggregator::new(late_test_options()).unwrap();
        live.set_trades(tape.clone()).unwrap();
        live.seal_bars(200);
        let rebuilt_before = live.work_stats().rebuilt_ticks;
        let imbalance = FootprintImbalanceOptions {
            ratio: 2.0,
            minimum_volume: 1.0,
            consecutive_levels: 2,
        };
        assert!(live.set_row_options(2, imbalance).unwrap());
        assert_eq!(live.work_stats().rebuilt_ticks, rebuilt_before);
        assert_eq!(live.sealed_bar_count(), 200);

        let mut expected = FootprintAggregator::new(FootprintAggregationOptions {
            ticks_per_row: 2,
            imbalance,
            ..late_test_options()
        })
        .unwrap();
        expected.set_trades(tape).unwrap();
        for (bar, fresh) in live.bars().iter().zip(expected.bars()) {
            assert_eq!(
                live.presented_bar(bar).as_ref(),
                expected.presented_bar(fresh).as_ref()
            );
        }
        assert_eq!(
            merged_poc_price(&live.bars()[7], 2, 2.0),
            live.presented_bar(&live.bars()[7]).poc_price
        );
    }

    #[test]
    fn display_rows_merge_in_one_two_five_steps_until_legible() {
        assert_eq!(footprint_row_merge(20.0, 16.0), 1);
        assert_eq!(footprint_row_merge(9.0, 16.0), 2);
        assert_eq!(footprint_row_merge(4.0, 16.0), 5);
        assert_eq!(footprint_row_merge(0.1, 16.0), 200);
        assert_eq!(footprint_row_merge(f64::NAN, 16.0), 1);
        assert_eq!(footprint_row_merge(1e-12, 16.0), MAXIMUM_ROW_MERGE);
    }

    #[test]
    fn automatic_rows_step_finer_only_past_the_deadband_and_coarser_at_once() {
        // The screenshot case: 0.1 ticks, a 12.5 px minimum. At 0.245 px per tick the fresh
        // choice is 100 ticks (10.0 rows); 5% more scale makes 50 ticks just legible.
        let minimum = 12.5;
        assert_eq!(settled_footprint_row_merge(0.245, minimum, 0), 100);
        assert_eq!(footprint_row_merge(0.257, minimum), 50);
        // 50 ticks are 12.85 px, inside the deadband: the 10.0 rows stay.
        assert_eq!(settled_footprint_row_merge(0.257, minimum, 100), 100);
        // Only a finer row clear of the deadband (>= 14.5 px) is taken.
        assert_eq!(settled_footprint_row_merge(0.3, minimum, 100), 50);
        // Compression steps coarser as soon as the current row is too short.
        assert_eq!(settled_footprint_row_merge(0.24, minimum, 50), 100);
        // A scale oscillating across the boundary never flips the rows.
        let mut merge = 100;
        for step in 0..40 {
            let row_px = if step % 2 == 0 { 0.247 } else { 0.262 };
            merge = settled_footprint_row_merge(row_px, minimum, merge);
            assert_eq!(merge, 100, "step {step}");
        }
        assert_eq!(settled_footprint_row_merge(f64::NAN, minimum, 100), 1);
    }

    #[test]
    fn merged_display_rows_sum_volumes_and_recompute_imbalance_and_poc() {
        let mut aggregator = FootprintAggregator::new(FootprintAggregationOptions {
            tick_size: 1.0,
            ticks_per_row: 1,
            bars: FootprintBarAggregation::Time {
                interval_micros: 60_000_000,
                anchor_micros: 0,
            },
            imbalance: FootprintImbalanceOptions {
                ratio: 3.0,
                minimum_volume: 1.0,
                consecutive_levels: 2,
            },
        })
        .unwrap();
        aggregator
            .set_trades(vec![
                trade(1, 100.0, 1.0, AggressorSide::Sell),
                trade(2, 101.0, 1.0, AggressorSide::Sell),
                trade(3, 102.0, 4.0, AggressorSide::Buy),
                trade(4, 103.0, 4.0, AggressorSide::Buy),
                trade(5, 104.0, 9.0, AggressorSide::Buy),
            ])
            .unwrap();
        let bar = &aggregator.bars()[0];
        let merged = merged_footprint_bar(bar, 2, aggregator.options().imbalance, 2.0);
        let rows = merged
            .levels
            .iter()
            .map(|level| (level.level, level.price, level.bid_volume, level.ask_volume))
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            [
                (50, 100.0, 2.0, 0.0),
                (51, 102.0, 0.0, 8.0),
                (52, 104.0, 0.0, 9.0)
            ]
        );
        assert!(merged.levels[1].ask_imbalance, "8 asks over 2 bids below");
        assert!(merged.levels[2].stacked_ask_imbalance);
        assert_eq!(merged.poc_level, 52);
        assert_eq!(merged.total_volume, bar.total_volume);
    }
}
