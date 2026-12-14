use std::borrow::Cow;
use std::fmt::Write as _;

use super::*;
use crate::footprint::{
    FootprintAggregationOptions, FootprintBar, FootprintCellMode, FootprintLevel, RowMergeMemory,
    footprint_row_price_bounds, merged_footprint_bar, merged_poc_price,
    settled_footprint_row_merge,
};

/// Three-bucket layer collector matching the stable `Rect -> other -> Text` paint order
/// without allocating a merge-sort buffer or sorting `out[start..]`.
#[derive(Default)]
struct FootprintLayerOut {
    rects: Vec<Prim>,
    other: Vec<Prim>,
    texts: Vec<Prim>,
}

impl FootprintLayerOut {
    fn push(&mut self, prim: Prim) {
        match prim {
            Prim::Rect { .. } => self.rects.push(prim),
            Prim::Text { .. } => self.texts.push(prim),
            _ => self.other.push(prim),
        }
    }

    fn flush_into(self, out: &mut Vec<Prim>) {
        out.reserve(self.rects.len() + self.other.len() + self.texts.len());
        out.extend(self.rects);
        out.extend(self.other);
        out.extend(self.texts);
    }
}

/// Pre-formatted bar summary lines reused between the width probe and the summary draw pass.
enum BarSummaryLines {
    Standard([String; 2]),
    Extended([String; 4]),
}

impl BarSummaryLines {
    fn as_slice(&self) -> &[String] {
        match self {
            Self::Standard(lines) => lines,
            Self::Extended(lines) => lines,
        }
    }
}

/// Fixed-capacity stack writer used for zero-allocation volume string width probes.
struct StackTextBuf {
    buf: [u8; 64],
    len: usize,
}

impl StackTextBuf {
    const fn new() -> Self {
        Self {
            buf: [0; 64],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        // Only valid UTF-8 chunks are written through `core::fmt::Write::write_str`.
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl core::fmt::Write for StackTextBuf {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let bytes = s.as_bytes();
        let remaining = self.buf.len().saturating_sub(self.len);
        let take = bytes.len().min(remaining);
        self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
        self.len += take;
        Ok(())
    }
}

/// Bars at least this wide (CSS px) print cell numbers.
const DETAIL_MIN_SPACING: f64 = 48.0;
/// Bars at least this wide draw volume cells; narrower bars draw a candle summary.
const CELLS_MIN_SPACING: f64 = 8.0;
/// Vertical room (CSS px) a printed row keeps around its glyphs for row rounding and the row gap.
pub(crate) const DETAIL_ROW_PADDING: f64 = 2.0;
/// A printed number needs this many font sizes of cell height.
const TEXT_HEIGHT: f64 = 1.05;
/// Dense rows shrink cell numbers down to this size (CSS px) before numbers give way to cells.
const MIN_CELL_FONT: f64 = 8.0;
/// Rows below the full-text minimum but at least this tall (CSS px) still print the POC row.
const POC_TEXT_MIN_ROW: f64 = 7.0;

/// Largest whole-device-px cell font, at most `font` CSS px, whose printed number fits a
/// `row_px`-tall row. Row height follows autoscale continuously while panning; whole device
/// pixels keep one size, and so one cached text raster per number, across that drift, and every
/// row of a frame prints at the same size.
fn fitted_cell_size(row_px: f64, font: f64, vpr: f64) -> f64 {
    (((row_px - DETAIL_ROW_PADDING) / TEXT_HEIGHT).min(font) * vpr)
        .floor()
        .max(0.0)
}
/// Display rows shorter than this (CSS px) merge when only cells draw.
const CELLS_MIN_ROW: f64 = 3.0;
/// Autoscale keeps a stored row at most this many font sizes tall, so a narrow-range bar stays a
/// compact column of numbers instead of stretching across the pane.
pub(crate) const ROW_HEIGHT_CAP: f64 = 1.6;
/// Average advance of a compact volume glyph relative to the font size.
const GLYPH_ADVANCE: f32 = 0.62;
/// Share of the bar slot the cluster occupies; the rest separates neighboring bars.
const CLUSTER_WIDTH: f64 = 0.9;
/// Candle body width (CSS px) beside the footprint rows.
const CANDLE_WIDTH: f64 = 5.0;
/// Gap (CSS px) between the candle and the value columns.
const CANDLE_GAP: f64 = 2.0;
/// Width (CSS px) of the point-of-control edge badges at `poc_width` 1; each extra width unit adds
/// one CSS px.
const POC_BADGE_WIDTH: f64 = 3.0;
/// Default bar fill opacity: a 50% translucent fill (`MARKET_VOLUME_ALPHA`) inside a full-opacity
/// 1 CSS px border in the same `--positive` / `--negative` token, giving each bar a crisp framed
/// depth look without introducing extra tokens.
pub(crate) const HISTOGRAM_ALPHA: u8 = aeris_charts_core::style::MARKET_VOLUME_ALPHA;
/// Default tint of a single imbalance's bid or ask; stacked runs are opaque.
pub(crate) const SINGLE_IMBALANCE_ALPHA: u8 = 150;
/// Lightest box-mode shade, as a share of the histogram opacity, for a near-zero row.
const BOX_MIN_SHADE: f64 = 0.22;
/// A placeholder cluster spanning more display rows than this draws one block per column, so an
/// OHLC bar whose range is vast relative to the row size stays bounded work.
const MAX_PLACEHOLDER_ROWS: i64 = 512;
/// Alpha of the `—` printed in placeholder cells and their summary.
pub(crate) const PLACEHOLDER_TEXT_ALPHA: u8 = 120;
/// Gap (CSS px) between a printed number and its column edge.
const NUMBER_PAD: f64 = 2.0;
/// Bar-summary text size relative to the font size.
const SUMMARY_FONT: f64 = 0.9;
/// Line advance of the two bar-summary lines relative to their text size.
const SUMMARY_LINE: f64 = 1.2;
/// Gap (CSS px) between a cluster's low row and its summary.
const SUMMARY_GAP: f64 = 3.0;
/// Maximum historical bars scanned rightward for naked POCs, stacked imbalance zones, and unfinished auctions.
const MAX_EXTENSION_LOOKBACK: usize = 512;
/// Maximum active extended zones/lines emitted per frame so large series remain strictly bounded.
const MAX_EXTENSION_PRIMITIVES: usize = 64;
/// Subtle alpha for extended stacked imbalance support/resistance zones.
const STACKED_ZONE_ALPHA: u8 = 38;
/// Subtle alpha for extended naked POC dashed lines.
const NAKED_POC_ALPHA: u8 = 185;
/// Subtle alpha for extended unfinished auction dotted lines.
const UNFINISHED_AUCTION_ALPHA: u8 = 160;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FootprintLod {
    Detailed,
    Cells,
    Summary,
}

#[derive(Clone, Copy)]
struct FootprintTextStyle<'a> {
    fallback_color: Color,
    cell_fill: Color,
    /// Negative-delta summary text color.
    negative_text: Color,
    /// Device-px width of the 1 CSS px border around each volume bar.
    bar_border: f32,
    size: f32,
    pad: f32,
    family: &'a str,
    weight: u16,
    strong_weight: u16,
    /// Cell numbers use the tight format ([`tight_volume`]) because the regular one does not fit.
    compact: bool,
    /// Only the POC row prints, at the minimum font, in rows too short for every row's numbers.
    poc_only: bool,
}

impl FootprintTextStyle<'_> {
    /// A cell number in this frame's format.
    fn volume_label(&self, value: f64) -> String {
        if self.compact {
            tight_volume(value)
        } else {
            compact_volume(value)
        }
    }
}

/// Imbalance flags as drawn: all off when the host hides imbalance highlights, so every cell
/// mode drops the tint and the strong weight together while the stored truth stays unchanged.
#[derive(Clone, Copy)]
struct DrawnImbalance {
    bid: bool,
    ask: bool,
    stacked_bid: bool,
    stacked_ask: bool,
}

impl DrawnImbalance {
    fn of(level: &FootprintLevel, visual: &crate::FootprintVisualOptions) -> Self {
        let shown = visual.show_imbalances;
        Self {
            bid: shown && (level.bid_imbalance || level.stacked_bid_imbalance),
            ask: shown && (level.ask_imbalance || level.stacked_ask_imbalance),
            stacked_bid: shown && level.stacked_bid_imbalance,
            stacked_ask: shown && level.stacked_ask_imbalance,
        }
    }

    const fn any(self) -> bool {
        self.bid || self.ask
    }
}

fn opacity_alpha(opacity: f64) -> u8 {
    (opacity.clamp(0.0, 1.0) * 255.0).round() as u8
}

const fn with_alpha(color: Color, alpha: u8) -> Color {
    Color::rgba(color.r(), color.g(), color.b(), alpha)
}

/// The OHLC a cluster's candle draws: a footprint bar's own, or a history row's.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ohlc {
    open: f64,
    high: f64,
    low: f64,
    close: f64,
}

impl Ohlc {
    const fn of(bar: &FootprintBar) -> Self {
        Self {
            open: bar.open,
            high: bar.high,
            low: bar.low,
            close: bar.close,
        }
    }
}

/// Device-px geometry of one cluster: the candle and one or two value columns. Single-column
/// modes put the candle on the left edge; dual-column modes center it between the columns.
#[derive(Clone, Copy)]
struct ClusterColumn {
    left: i32,
    right: i32,
    candle_left: i32,
    candle_width: i32,
    /// The only column of single-column modes; the left column of dual-column modes.
    first: (i32, i32),
    /// The right column of dual-column modes.
    second: Option<(i32, i32)>,
}

impl ClusterColumn {
    fn new(x: f64, spacing: f64, hpr: f64, mode: FootprintCellMode) -> Self {
        let center = (x * hpr).round() as i32;
        let span = ((spacing * CLUSTER_WIDTH) * hpr).round().max(1.0) as i32;
        let mut candle_width = ((CANDLE_WIDTH * hpr).round() as i32)
            .max(3)
            .min((span / 4).max(1));
        let wick = candle_wick(hpr, candle_width);
        // The wick centers on the body only when both have the same parity; at fractional DPRs
        // (1.25 gives a 6 px body and a 1 px wick) one side of the body would be a pixel wider.
        if (candle_width - wick) % 2 != 0 {
            candle_width = if candle_width > 1 {
                candle_width - 1
            } else {
                candle_width + 1
            };
        }
        let wick = candle_wick(hpr, candle_width);
        // Canonical wick left edge matching `candles.rs` and `crosshair.rs` (`center - wick / 2`).
        let wick_left = center - wick / 2;
        let mut outer_width = span.max(wick);
        if (outer_width - wick) % 2 != 0 && outer_width > wick {
            outer_width -= 1;
        }
        let outer_left = wick_left - (outer_width - wick) / 2;
        let outer_right = outer_left + outer_width;
        let gap = ((CANDLE_GAP * hpr).round() as i32).max(1);
        if mode.is_dual_column() {
            // Anchor the candle body symmetrically around `wick_left` so its wick lands on the
            // exact same device-pixel column(s) as the vertical crosshair and ordinary
            // candlesticks at every spacing and DPR.
            let candle_left = wick_left - (candle_width - wick) / 2;
            let candle_right = candle_left + candle_width;
            let side = ((outer_width - candle_width) / 2 - gap).max(1);
            let first_right = candle_left - gap;
            let first_left = first_right - side;
            let second_left = candle_right + gap;
            let second_right = second_left + side;
            // Keep outer bounds within `span` when zoomed out into summary LOD so adjacent
            // summary candles never overlap, while aligning to the two columns when they fit.
            let (left, right) = if outer_width >= candle_width + 2 * gap + 2 {
                (first_left, second_right)
            } else {
                (outer_left, outer_right)
            };
            Self {
                left,
                right,
                candle_left,
                candle_width,
                first: (first_left, first_right),
                second: Some((second_left, second_right)),
            }
        } else {
            Self {
                left: outer_left,
                right: outer_right,
                candle_left: outer_left,
                candle_width,
                first: (
                    (outer_left + candle_width + gap).min(outer_right - 1),
                    outer_right,
                ),
                second: None,
            }
        }
    }

    fn columns(self) -> impl Iterator<Item = (i32, i32)> {
        std::iter::once(self.first).chain(self.second)
    }

    /// Device-px width of the narrowest value column.
    fn narrowest(self) -> i32 {
        self.columns()
            .map(|(left, right)| right - left)
            .min()
            .unwrap_or(0)
    }
}

/// The footprint's visual options with its cell bars resolved for the painted theme. Cell bars
/// follow the platform order-book bar style: buy bars `--positive`, sell bars the order-book
/// Resolves footprint visual defaults: both themes share `--positive` and `--negative` (`CSS.md`
/// §10, no separate order-book sell token), and an unset `range_down_color` follows `bid_color`.
fn themed_footprint_visual(
    visual: &crate::FootprintVisualOptions,
) -> crate::FootprintVisualOptions {
    let mut themed = visual.clone();
    themed.range_down_color = Some(visual.range_down_color.unwrap_or(visual.bid_color));
    themed
}

/// CSS px row height that prints `font` px cell numbers.
pub(crate) fn legible_row_px(font: f64) -> f64 {
    font * TEXT_HEIGHT + DETAIL_ROW_PADDING
}

/// CSS px the bar summary takes under a cluster (2 lines standard, 4 lines extended), or 0 when
/// it is off or the pane is too short to spare it. Autoscale reserves the same height below the
/// lowest bar so its summary stays on screen.
pub(crate) fn footprint_summary_height(
    visual: &crate::FootprintVisualOptions,
    pane_height: f64,
) -> f64 {
    if !visual.show_bar_summary {
        return 0.0;
    }
    let lines = if visual.show_extended_summary {
        4.0
    } else {
        2.0
    };
    let height = (SUMMARY_GAP + lines * visual.font_size * SUMMARY_FONT * SUMMARY_LINE).ceil();
    if pane_height >= height * 4.0 {
        height
    } else {
        0.0
    }
}

/// The `Δ delta` and `V volume` lines printed under a cluster.
fn summary_lines(bar: &FootprintBar) -> [String; 2] {
    [
        format!("Δ {}", compact_volume(bar.delta)),
        format!("V {}", compact_volume(bar.total_volume)),
    ]
}

/// Extended four-line ExoCharts-style footer: `Δ delta`, `delta%`, `V volume`, and `Σ cvd`.
fn extended_summary_lines(bar: &FootprintBar, cvd: f64) -> [String; 4] {
    let pct = if bar.total_volume > 0.0 {
        (bar.delta / bar.total_volume) * 100.0
    } else {
        0.0
    };
    let sign = if pct > 0.0 { "+" } else { "" };
    [
        format!("Δ {}", compact_volume(bar.delta)),
        format!("{sign}{pct:.0}%"),
        format!("V {}", compact_volume(bar.total_volume)),
        format!("Σ {}", compact_volume(cvd)),
    ]
}

/// The summary of a placeholder cluster: the same lines with `—` for every unknown value.
fn placeholder_summary_lines(extended: bool) -> Vec<&'static str> {
    if extended {
        vec!["Δ —", "—", "V —", "Σ —"]
    } else {
        vec!["Δ —", "V —"]
    }
}

/// The values a mode prints in a row's first and second column.
fn cell_values(mode: FootprintCellMode, level: &FootprintLevel) -> [Option<f64>; 2] {
    match mode {
        FootprintCellMode::VolumeProfile | FootprintCellMode::VolumeBox => {
            [Some(level.total_volume), None]
        }
        FootprintCellMode::DeltaProfile => [Some(level.delta), None],
        FootprintCellMode::BidAskProfile | FootprintCellMode::BidAskBox => {
            [Some(level.bid_volume), Some(level.ask_volume)]
        }
        FootprintCellMode::DeltaVolumeSplit => [Some(level.delta), Some(level.total_volume)],
    }
}

impl ChartEngine {
    /// OHLC rows of footprint `id`'s history series in the visible range that have no
    /// order-flow bar, with their x coordinate. `covered` holds the footprint's own visible
    /// logical indices in ascending order.
    fn footprint_history_rows(
        &self,
        id: SeriesId,
        from: i64,
        to: i64,
        covered: &[i64],
    ) -> Vec<(f64, Ohlc)> {
        let Some((source, offset)) = self
            .footprint_history_series(id)
            .and_then(|source| Some((source, i64::from(self.series_entry(source)?.bar_offset))))
        else {
            return Vec::new();
        };
        let plot = self.data.plot(source);
        plot.visible_rows(from.saturating_sub(offset), to.saturating_sub(offset))
            .filter(|row| !plot.is_whitespace_row(*row))
            .filter_map(|row| {
                let logical = plot.index_at(row)? + offset;
                if covered.binary_search(&logical).is_ok() {
                    return None;
                }
                let ohlc = Ohlc {
                    open: plot.value_at(row, PlotValueIndex::Open),
                    high: plot.value_at(row, PlotValueIndex::High),
                    low: plot.value_at(row, PlotValueIndex::Low),
                    close: plot.value_at(row, PlotValueIndex::Close),
                };
                [ohlc.open, ohlc.high, ohlc.low, ohlc.close]
                    .iter()
                    .all(|value| value.is_finite())
                    .then(|| (self.time_scale.index_to_coordinate(logical), ohlc))
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_footprint_series_frame(
        &self,
        rs: ResolvedSeries,
        from: i64,
        to: i64,
        hpr: f64,
        vpr: f64,
        out: &mut Vec<Prim>,
        scale: &PriceScaleCore,
    ) {
        let Some(state) = self
            .series_entry(rs.id)
            .and_then(|series| series.footprint.as_ref())
        else {
            return;
        };
        let Some(stream) = self.trade_stream(state.trade_stream_id) else {
            return;
        };
        let mut layers = FootprintLayerOut::default();
        let themed = themed_footprint_visual(&state.visual);
        let visual = &themed;
        let mode = visual.cell_mode;
        let plot = self.data.plot(rs.id);
        let spacing = self.time_scale.bar_spacing();
        let font_size = visual.font_size;
        let stored = stream.options();
        let bars = plot
            .visible_rows(from, to)
            .filter_map(|row| {
                let bar = stream.bars().get(row)?;
                let logical = plot.index_at(row)?;
                Some((
                    row,
                    logical,
                    self.time_scale.index_to_coordinate(logical),
                    bar,
                ))
            })
            .collect::<Vec<_>>();
        let covered = bars
            .iter()
            .map(|(_, logical, ..)| *logical)
            .collect::<Vec<_>>();
        let history = self.footprint_history_rows(rs.id, from, to, &covered);
        // One merge factor per frame keeps rows aligned across every visible bar.
        let reference_close = bars
            .last()
            .map(|(.., bar)| bar.close)
            .or_else(|| history.last().map(|(_, ohlc)| ohlc.close));
        let stored_row_px = reference_close.map_or(0.0, |close| {
            let lower = scale.price_to_coordinate(close, rs.base_value);
            let upper = scale.price_to_coordinate(close + stored.row_size(), rs.base_value);
            (lower - upper).abs()
        });
        let wide = spacing >= DETAIL_MIN_SPACING;
        // Merged rows keep the configured font; unmerged dense rows shrink it instead. The merge
        // only moves with the scale and has hysteresis against the last frame's, so autoscale
        // drift near a 1-2-5 boundary never flips the row size tick to tick.
        let merge = if visual.adaptive_rows {
            let minimum = if wide {
                legible_row_px(font_size)
            } else {
                CELLS_MIN_ROW
            };
            let current = state
                .row_merge
                .get()
                .filter(|memory| {
                    memory.minimum_px == minimum && memory.stored_row_size == stored.row_size()
                })
                .map_or(0, |memory| memory.merge);
            let merge = settled_footprint_row_merge(stored_row_px, minimum, current);
            state.row_merge.set(Some(RowMergeMemory {
                merge,
                minimum_px: minimum,
                stored_row_size: stored.row_size(),
            }));
            merge
        } else {
            1
        };
        let aggregation = FootprintAggregationOptions {
            ticks_per_row: stored.ticks_per_row.saturating_mul(merge),
            ..stored
        };
        let row_px = stored_row_px * f64::from(merge);
        // One whole-device-px size prints every number of the frame. Rows too short for it keep
        // the POC row's numbers at the minimum size before numbers give way to bars.
        let min_cell_size = (MIN_CELL_FONT.min(font_size) * vpr).floor();
        let row_cell_size = fitted_cell_size(row_px, font_size, vpr);
        let poc_only = wide && row_cell_size < min_cell_size && row_px >= POC_TEXT_MIN_ROW;
        let lod = if wide && (row_cell_size >= min_cell_size || poc_only) {
            FootprintLod::Detailed
        } else if spacing >= CELLS_MIN_SPACING && row_px * vpr >= 2.0 {
            FootprintLod::Cells
        } else {
            FootprintLod::Summary
        };

        let layout = &self.options.get().layout;
        let family = visual
            .font_family
            .clone()
            .unwrap_or_else(|| layout.font_family.clone());
        // Every footprint number prints in the theme's `--text-primary` (platform design system
        // "Order book and footprint"); a host text color stays authoritative.
        let (r, g, b) = match self.surface_theme() {
            crate::ChartTheme::Light => aeris_charts_core::style::LIGHT_TEXT_PRIMARY_RGB,
            crate::ChartTheme::Dark => aeris_charts_core::style::DARK_TEXT_PRIMARY_RGB,
        };
        let foreground = Color::rgb(r, g, b);
        let fallback_text = visual.text_color.unwrap_or(foreground);
        let surface = Color::parse_css(&layout.background.color).unwrap_or(Color::rgb(
            aeris_charts_core::style::DEFAULT_SURFACE_PRIMARY_RGB.0,
            aeris_charts_core::style::DEFAULT_SURFACE_PRIMARY_RGB.1,
            aeris_charts_core::style::DEFAULT_SURFACE_PRIMARY_RGB.2,
        ));
        // Light cells use the raised tile tone: the secondary surface is too close to white to read
        // as a tile. Dark cells use `--surface-secondary`, already distinct from the chart.
        let cell_fill = visual.cell_color.unwrap_or_else(|| {
            let (r, g, b) = if surface.luminance() > 160.0 {
                aeris_charts_core::style::LIGHT_SURFACE_SECONDARY_RGB
            } else {
                aeris_charts_core::style::DARK_SURFACE_SECONDARY_RGB
            };
            Color::rgb(r, g, b)
        });
        let text_style = FootprintTextStyle {
            fallback_color: fallback_text,
            cell_fill,
            bar_border: aeris_charts_core::style::border_width_device_px(hpr) as f32,
            negative_text: state.visual.negative_delta_color,
            size: (font_size * vpr) as f32,
            pad: (NUMBER_PAD * hpr).round().max(1.0) as f32,
            family: &family,
            weight: visual.text_weight,
            strong_weight: visual.strong_text_weight,
            compact: false,
            poc_only: false,
        };
        let mut cell_style = FootprintTextStyle {
            size: (if poc_only {
                min_cell_size
            } else {
                row_cell_size
            })
            .max(1.0) as f32,
            poc_only,
            ..text_style
        };
        let poc_color = visual.poc_color.solid();

        if visual.show_naked_pocs
            || visual.show_stacked_imbalance_zones
            || visual.show_unfinished_auctions
        {
            self.push_footprint_extensions(
                rs.id,
                stream.bars(),
                spacing,
                hpr,
                vpr,
                scale,
                rs.base_value,
                visual,
                &aggregation,
                poc_color,
                &mut layers,
            );
        }

        let geometry = RowGeometry {
            scale,
            base_value: rs.base_value,
            hpr,
            vpr,
            visual,
            aggregation: &aggregation,
        };
        if lod == FootprintLod::Summary {
            for (.., x, source) in &bars {
                let poc_price = merged_poc_price(source, stored.ticks_per_row, stored.row_size());
                push_summary_candle(
                    &mut layers,
                    Ohlc::of(source),
                    Some(poc_price),
                    ClusterColumn::new(*x, spacing, hpr, mode),
                    &geometry,
                    poc_color,
                );
            }
            for (x, ohlc) in &history {
                push_summary_candle(
                    &mut layers,
                    *ohlc,
                    None,
                    ClusterColumn::new(*x, spacing, hpr, mode),
                    &geometry,
                    poc_color,
                );
            }
        } else {
            // Stored levels are per tick; display rows group `ticks_per_row` of them.
            let presented = bars
                .iter()
                .map(|(row, _, x, source)| {
                    let bar = if aggregation.ticks_per_row > 1 {
                        Cow::Owned(merged_footprint_bar(
                            source,
                            aggregation.ticks_per_row,
                            stored.imbalance,
                            aggregation.row_size(),
                        ))
                    } else {
                        Cow::Borrowed(*source)
                    };
                    (*row, *x, bar)
                })
                .collect::<Vec<_>>();
            // One size and one number format print every cluster. The size shrinks until the
            // widest value fits the narrowest column; below the minimum size the tight format
            // takes over. A value that still does not fit is skipped by itself, never truncated,
            // so one tiny fractional size can no longer blank every cluster.
            if lod == FootprintLod::Detailed {
                let room = ClusterColumn::new(0.0, spacing, hpr, mode).narrowest() as f32
                    - 2.0 * cell_style.pad
                    - 2.0;
                let fitted_size = |measure_len: fn(f64) -> usize| {
                    let widest = presented
                        .iter()
                        .flat_map(|(_, _, bar)| {
                            bar.levels
                                .iter()
                                .filter(move |level| !poc_only || level.level == bar.poc_level)
                        })
                        .flat_map(|level| cell_values(mode, level))
                        .flatten()
                        .map(measure_len)
                        .max()
                        .unwrap_or(1);
                    (room / (widest as f32 * GLYPH_ADVANCE)).floor()
                };
                let minimum = min_cell_size as f32;
                let regular = fitted_size(compact_volume_char_len);
                if regular >= minimum {
                    cell_style.size = cell_style.size.min(regular);
                } else {
                    cell_style.compact = true;
                    cell_style.size = cell_style
                        .size
                        .min(fitted_size(tight_volume_char_len).max(minimum));
                }
            }
            // Running cumulative delta up to each visible bar when extended summary is active.
            let first_row = presented.first().map_or(0, |(row, _, _)| *row);
            let mut running_cvd: f64 = if visual.show_extended_summary {
                stream.bars().iter().take(first_row).map(|b| b.delta).sum()
            } else {
                0.0
            };
            let cvds: Vec<f64> = presented
                .iter()
                .map(|(_, _, bar)| {
                    if visual.show_extended_summary {
                        running_cvd += bar.delta;
                        running_cvd
                    } else {
                        0.0
                    }
                })
                .collect();
            // The summary depends only on the cluster width, never on the row height, so it stays
            // under every cluster when vertical compression drops the cell numbers. It prints on
            // every cluster or none of them. Format each bar's summary lines once and reuse them.
            let summary_style = FootprintTextStyle {
                size: (font_size * SUMMARY_FONT * vpr) as f32,
                ..text_style
            };
            let summary_height_ok = footprint_summary_height(visual, scale.height()) > 0.0;
            let mut preformatted_summaries: Vec<BarSummaryLines> = if summary_height_ok {
                presented
                    .iter()
                    .zip(&cvds)
                    .map(|((_, _, bar), cvd)| {
                        if visual.show_extended_summary {
                            BarSummaryLines::Extended(extended_summary_lines(bar, *cvd))
                        } else {
                            BarSummaryLines::Standard(summary_lines(bar))
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let summary = summary_height_ok && {
                let column = ClusterColumn::new(0.0, spacing, hpr, mode);
                let widest = preformatted_summaries
                    .iter()
                    .flat_map(|lines| lines.as_slice())
                    .map(|line| text_width(line, &summary_style))
                    .fold(0.0_f32, f32::max);
                widest + 2.0 * summary_style.pad <= (column.right - column.left) as f32
            };
            if !summary {
                preformatted_summaries.clear();
            }
            let text = (lod == FootprintLod::Detailed).then_some(&cell_style);
            let mut summaries_iter = preformatted_summaries.into_iter();
            for ((_, x, bar), cvd) in presented.iter().zip(&cvds) {
                let column = ClusterColumn::new(*x, spacing, hpr, mode);
                push_bar_frame(
                    &mut layers,
                    bar,
                    column,
                    &geometry,
                    &cell_style,
                    text,
                    poc_color,
                );
                if let Some(lines) = summaries_iter.next() {
                    push_bar_summary(
                        &mut layers,
                        bar,
                        *cvd,
                        lines,
                        column,
                        &geometry,
                        &summary_style,
                    );
                }
            }
            for (x, ohlc) in &history {
                let column = ClusterColumn::new(*x, spacing, hpr, mode);
                push_placeholder_frame(&mut layers, *ohlc, column, &geometry, &cell_style, text);
                if summary {
                    push_placeholder_summary(&mut layers, *ohlc, column, &geometry, &summary_style);
                }
            }
        }
        // Fills, then outlines, then text: clusters never overlap, so this layering paints the
        // same pixels while letting batching executors draw the series in a few calls instead of
        // one per alternating fill and number.
        layers.flush_into(out);
    }

    /// Emits bounded ExoCharts-style footprint extensions behind the clusters:
    /// - Naked bar POCs (dashed lines extended rightward until tested by a subsequent bar)
    /// - Stacked bid/ask imbalance zones (translucent bands extended rightward until tested)
    /// - Unfinished auctions (dotted lines at bar extremes with non-zero opposing volume)
    #[allow(clippy::too_many_arguments)]
    fn push_footprint_extensions(
        &self,
        series_id: u32,
        all_bars: &[FootprintBar],
        spacing: f64,
        hpr: f64,
        vpr: f64,
        scale: &PriceScaleCore,
        base_value: f64,
        visual: &crate::FootprintVisualOptions,
        aggregation: &FootprintAggregationOptions,
        poc_color: Color,
        out: &mut FootprintLayerOut,
    ) {
        if all_bars.len() < 2 {
            return;
        }
        let plot = self.data.plot(series_id);
        let plot_right = (self.time_scale.width() * hpr).round() as i32;
        if plot_right <= 0 {
            return;
        }
        let scan_start = all_bars.len().saturating_sub(MAX_EXTENSION_LOOKBACK);
        let completed_end = all_bars.len().saturating_sub(1);
        let line_width = (1.0 * vpr).round().max(1.0) as i32;
        let with_alpha = |c: Color, alpha: u8| Color::rgba(c.r(), c.g(), c.b(), alpha);
        let naked_poc_color = with_alpha(poc_color, NAKED_POC_ALPHA);
        let ask_zone_color = with_alpha(visual.stacked_ask_color, STACKED_ZONE_ALPHA);
        let bid_zone_color = with_alpha(visual.stacked_bid_color, STACKED_ZONE_ALPHA);
        let unfinished_high_color =
            with_alpha(visual.positive_delta_color, UNFINISHED_AUCTION_ALPHA);
        let unfinished_low_color =
            with_alpha(visual.negative_delta_color, UNFINISHED_AUCTION_ALPHA);
        let mut emitted = 0usize;

        // Running suffix extrema over `all_bars[idx + 1..]`: exact for extreme tests and an
        // O(1) early-reject for naked POCs (inside [suffix_min_low, suffix_max_high], we still
        // check each subsequent bar's interval so price gaps never falsely mark a POC tested).
        let mut suffix_min_low = all_bars[completed_end].low;
        let mut suffix_max_high = all_bars[completed_end].high;

        for idx in (scan_start..completed_end).rev() {
            if emitted >= MAX_EXTENSION_PRIMITIVES {
                break;
            }
            let source = &all_bars[idx];
            if let Some(logical) = plot.index_at(idx) {
                let x_start = ClusterColumn::new(
                    self.time_scale.index_to_coordinate(logical),
                    spacing,
                    hpr,
                    visual.cell_mode,
                )
                .right
                .max(0);
                if x_start < plot_right {
                    let subsequent = &all_bars[idx + 1..];

                    // 1. Naked bar POC: untested by every subsequent bar's [low, high].
                    if visual.show_naked_pocs && emitted < MAX_EXTENSION_PRIMITIVES {
                        let poc_price = merged_poc_price(
                            source,
                            aggregation.ticks_per_row,
                            aggregation.row_size(),
                        );
                        let tested = poc_price >= suffix_min_low
                            && poc_price <= suffix_max_high
                            && subsequent
                                .iter()
                                .any(|b| b.low <= poc_price && poc_price <= b.high);
                        if !tested {
                            let y = (scale.price_to_coordinate(poc_price, base_value) * vpr).round()
                                as i32;
                            out.push(Prim::HLine {
                                y,
                                x0: x_start,
                                x1: plot_right,
                                width: line_width,
                                style: LineStyle::Dashed,
                                color: naked_poc_color,
                            });
                            emitted += 1;
                        }
                    }

                    // 2. Unfinished auctions: non-zero bid at bar high or non-zero ask at bar low.
                    if visual.show_unfinished_auctions
                        && source.levels.len() >= 2
                        && emitted < MAX_EXTENSION_PRIMITIVES
                    {
                        if let Some(top) = source.levels.last()
                            && top.bid_volume > 0.0
                            && suffix_max_high < source.high
                        {
                            let y = (scale.price_to_coordinate(source.high, base_value) * vpr)
                                .round() as i32;
                            out.push(Prim::HLine {
                                y,
                                x0: x_start,
                                x1: plot_right,
                                width: line_width,
                                style: LineStyle::Dotted,
                                color: unfinished_high_color,
                            });
                            emitted += 1;
                        }
                        if emitted < MAX_EXTENSION_PRIMITIVES
                            && let Some(bottom) = source.levels.first()
                            && bottom.ask_volume > 0.0
                            && suffix_min_low > source.low
                        {
                            let y = (scale.price_to_coordinate(source.low, base_value) * vpr)
                                .round() as i32;
                            out.push(Prim::HLine {
                                y,
                                x0: x_start,
                                x1: plot_right,
                                width: line_width,
                                style: LineStyle::Dotted,
                                color: unfinished_low_color,
                            });
                            emitted += 1;
                        }
                    }

                    // 3. Stacked imbalance zones: contiguous stacked bid/ask runs extended until tested.
                    if visual.show_stacked_imbalance_zones && emitted < MAX_EXTENSION_PRIMITIVES {
                        let merged = if aggregation.ticks_per_row > 1 {
                            Cow::Owned(merged_footprint_bar(
                                source,
                                aggregation.ticks_per_row,
                                aggregation.imbalance,
                                aggregation.row_size(),
                            ))
                        } else {
                            Cow::Borrowed(source)
                        };
                        for (is_ask, low_price, high_price) in
                            stacked_imbalance_zones(&merged, aggregation.row_size())
                        {
                            if emitted >= MAX_EXTENSION_PRIMITIVES {
                                break;
                            }
                            let maybe_tested = if is_ask {
                                suffix_min_low <= high_price
                            } else {
                                suffix_max_high >= low_price
                            };
                            let test_idx = if maybe_tested {
                                subsequent.iter().position(|b| {
                                    if is_ask {
                                        b.low <= high_price
                                    } else {
                                        b.high >= low_price
                                    }
                                })
                            } else {
                                None
                            };
                            let x_end = match test_idx {
                                Some(offset) => plot.index_at(idx + 1 + offset).map_or(
                                    plot_right,
                                    |test_logical| {
                                        ClusterColumn::new(
                                            self.time_scale.index_to_coordinate(test_logical),
                                            spacing,
                                            hpr,
                                            visual.cell_mode,
                                        )
                                        .left
                                        .clamp(x_start, plot_right)
                                    },
                                ),
                                None => plot_right,
                            };
                            if x_end <= x_start {
                                continue;
                            }
                            let top = (scale.price_to_coordinate(high_price, base_value) * vpr)
                                .round() as i32;
                            let bottom = (scale.price_to_coordinate(low_price, base_value) * vpr)
                                .round() as i32;
                            let rect_top = top.min(bottom);
                            let rect_height = (bottom - top).abs().max(2);
                            out.push(Prim::Rect {
                                rect: IRect {
                                    x: x_start,
                                    y: rect_top,
                                    w: x_end - x_start,
                                    h: rect_height,
                                },
                                color: if is_ask {
                                    ask_zone_color
                                } else {
                                    bid_zone_color
                                },
                            });
                            emitted += 1;
                        }
                    }
                }
            }
            suffix_min_low = suffix_min_low.min(source.low);
            suffix_max_high = suffix_max_high.max(source.high);
        }
    }
}

/// Extracts contiguous stacked imbalance runs from a footprint bar as `(is_ask, low_price, high_price)`.
fn stacked_imbalance_zones(bar: &FootprintBar, row_size: f64) -> Vec<(bool, f64, f64)> {
    let mut zones = Vec::new();
    let half_row = row_size * 0.5;
    for is_ask in [true, false] {
        let mut run_start: Option<f64> = None;
        let mut run_end: f64 = 0.0;
        for level in &bar.levels {
            let flagged = if is_ask {
                level.stacked_ask_imbalance
            } else {
                level.stacked_bid_imbalance
            };
            if flagged {
                let low = level.price - half_row;
                let high = level.price + half_row;
                match run_start {
                    None => {
                        run_start = Some(low);
                        run_end = high;
                    }
                    Some(_) => {
                        run_end = high;
                    }
                }
            } else if let Some(start) = run_start.take() {
                zones.push((is_ask, start, run_end));
            }
        }
        if let Some(start) = run_start {
            zones.push((is_ask, start, run_end));
        }
    }
    zones
}

/// Price-to-device mapping and options shared by every row of one footprint frame.
struct RowGeometry<'a> {
    scale: &'a PriceScaleCore,
    base_value: f64,
    hpr: f64,
    vpr: f64,
    visual: &'a crate::FootprintVisualOptions,
    aggregation: &'a FootprintAggregationOptions,
}

impl RowGeometry<'_> {
    fn y(&self, price: f64) -> i32 {
        (self.scale.price_to_coordinate(price, self.base_value) * self.vpr).round() as i32
    }

    /// Display-row range of `[low, high]` clipped to the pane: a sparse or OHLC-only bar can span
    /// far more rows than are on screen.
    fn visible_rows(&self, low: f64, high: f64) -> Option<(i64, i64)> {
        let scale = self.scale;
        let edge_a = scale.coordinate_to_price(scale.pane_offset(), self.base_value);
        let edge_b =
            scale.coordinate_to_price(scale.pane_offset() + scale.height(), self.base_value);
        if !edge_a.is_finite() || !edge_b.is_finite() {
            return None;
        }
        let aggregation = self.aggregation;
        let first = aggregation
            .row_level(low)
            .max(aggregation.row_level(edge_a.min(edge_b)));
        let last = aggregation
            .row_level(high)
            .min(aggregation.row_level(edge_a.max(edge_b)));
        (first <= last).then_some((first, last))
    }

    /// Device-px cell of display row `row`.
    fn row(&self, row: i64) -> CellRect {
        let lower = row as f64 * self.aggregation.row_size() - self.aggregation.tick_size / 2.0;
        row_cell(
            self.scale,
            self.base_value,
            self.vpr,
            lower,
            lower + self.aggregation.row_size(),
        )
        .0
    }

    fn candle_color(&self, ohlc: Ohlc) -> Color {
        let visual = self.visual;
        if ohlc.close >= ohlc.open {
            visual.range_up_color.unwrap_or(visual.ask_color)
        } else {
            visual.range_down_color.unwrap_or(visual.bid_color)
        }
        .solid()
    }
}

#[derive(Clone, Copy)]
struct CellRect {
    top: i32,
    height: i32,
}

#[derive(Clone, Copy)]
struct VolumeMaxima {
    /// Larger of the bar's peak bid and peak ask, so both sides share one scale.
    side: f64,
    total: f64,
    abs_delta: f64,
}

fn bar_volume_maxima(bar: &FootprintBar) -> VolumeMaxima {
    let mut maxima = VolumeMaxima {
        side: 0.0,
        total: 0.0,
        abs_delta: 0.0,
    };
    for level in &bar.levels {
        maxima.side = maxima.side.max(level.bid_volume).max(level.ask_volume);
        maxima.total = maxima.total.max(level.total_volume);
        maxima.abs_delta = maxima.abs_delta.max(level.delta.abs());
    }
    maxima
}

/// Device-px row between two prices and its full height before the row gap. A 1 device px gap
/// separates stacked rows without costing dense rows bar height on high-DPI displays.
fn row_cell(
    scale: &PriceScaleCore,
    base_value: f64,
    vpr: f64,
    lower_price: f64,
    upper_price: f64,
) -> (CellRect, i32) {
    let upper = scale.price_to_coordinate(upper_price, base_value);
    let lower = scale.price_to_coordinate(lower_price, base_value);
    let top = (upper.min(lower) * vpr).round() as i32;
    let bottom = (upper.max(lower) * vpr).round() as i32;
    let full_height = (bottom - top).max(1);
    let height = if full_height > 2 {
        full_height - 1
    } else {
        full_height
    };
    (CellRect { top, height }, full_height)
}

/// How far a side cell's fill reaches across its column.
#[derive(Clone, Copy)]
enum Extent {
    /// A histogram bar `value / peak` of the column wide, anchored at the candle side.
    Proportional { value: f64, peak: f64 },
    /// A uniform box spanning the column.
    Full,
}

/// One value column of one row: its fill and its printed label.
struct SideCell {
    label: String,
    fill: Color,
    extent: Extent,
    /// Printed in the strong weight (imbalanced).
    strong: bool,
    /// Glyph color override; `None` picks the contrast color over the fill.
    text_color: Option<Color>,
}

/// The fill hue of a row's total volume: the net delta's sign, or the unclassified color when
/// the classified sides balance.
fn volume_hue(
    level: &FootprintLevel,
    visual: &crate::FootprintVisualOptions,
    neutral: Color,
) -> Color {
    if level.delta > 0.0 {
        visual.positive_delta_color
    } else if level.delta < 0.0 {
        visual.negative_delta_color
    } else {
        visual.unclassified_color.unwrap_or(neutral)
    }
}

/// A box shade: the side hue whose alpha climbs with `value / peak`, so heavy rows stand out
/// while every box keeps the same size. A zero row is the neutral tile.
fn box_shade(base: Color, value: f64, peak: f64, opacity: f64, tile: Color) -> Color {
    if peak <= 0.0 || value <= 0.0 {
        return tile;
    }
    let t = (value / peak).clamp(0.0, 1.0).powf(0.6);
    let alpha = 255.0 * opacity.clamp(0.0, 1.0) * (BOX_MIN_SHADE + (1.0 - BOX_MIN_SHADE) * t);
    with_alpha(base, alpha.round().clamp(1.0, 255.0) as u8)
}

/// The cells of one footprint row in the active mode, in column order.
fn row_cells(
    level: &FootprintLevel,
    maxima: VolumeMaxima,
    visual: &crate::FootprintVisualOptions,
    style: &FootprintTextStyle<'_>,
) -> [Option<SideCell>; 2] {
    let histogram = |color: Color| with_alpha(color, opacity_alpha(visual.histogram_opacity));
    let drawn = DrawnImbalance::of(level, visual);
    let total_cell = |boxed: bool| {
        let hue = volume_hue(level, visual, style.fallback_color);
        SideCell {
            label: style.volume_label(level.total_volume),
            fill: if boxed {
                box_shade(
                    hue,
                    level.total_volume,
                    maxima.total,
                    visual.histogram_opacity,
                    style.cell_fill,
                )
            } else {
                histogram(hue)
            },
            extent: if boxed {
                Extent::Full
            } else {
                Extent::Proportional {
                    value: level.total_volume,
                    peak: maxima.total,
                }
            },
            strong: drawn.any(),
            text_color: None,
        }
    };
    let delta_cell = || SideCell {
        label: style.volume_label(level.delta),
        fill: histogram(if level.delta >= 0.0 {
            visual.positive_delta_color
        } else {
            visual.negative_delta_color
        }),
        extent: Extent::Proportional {
            value: level.delta.abs(),
            peak: maxima.abs_delta,
        },
        strong: drawn.any(),
        text_color: None,
    };
    let side_cell = |volume: f64,
                     hue: Color,
                     imbalanced: bool,
                     stacked: bool,
                     stacked_color: Color,
                     boxed: bool| {
        let fill = if imbalanced {
            imbalance_cell(stacked_color, stacked, visual)
        } else if boxed {
            box_shade(
                hue,
                volume,
                maxima.side,
                visual.histogram_opacity,
                style.cell_fill,
            )
        } else {
            histogram(hue)
        };
        SideCell {
            label: style.volume_label(volume),
            fill,
            extent: if boxed {
                Extent::Full
            } else {
                Extent::Proportional {
                    value: volume,
                    peak: maxima.side,
                }
            },
            strong: imbalanced,
            text_color: None,
        }
    };
    let bid_ask = |boxed: bool| {
        [
            Some(side_cell(
                level.bid_volume,
                visual.bid_color,
                drawn.bid,
                drawn.stacked_bid,
                visual.stacked_bid_color,
                boxed,
            )),
            Some(side_cell(
                level.ask_volume,
                visual.ask_color,
                drawn.ask,
                drawn.stacked_ask,
                visual.stacked_ask_color,
                boxed,
            )),
        ]
    };
    match visual.cell_mode {
        FootprintCellMode::VolumeProfile => [Some(total_cell(false)), None],
        FootprintCellMode::VolumeBox => [Some(total_cell(true)), None],
        FootprintCellMode::DeltaProfile => [Some(delta_cell()), None],
        FootprintCellMode::DeltaVolumeSplit => [Some(delta_cell()), Some(total_cell(false))],
        FootprintCellMode::BidAskProfile => bid_ask(false),
        FootprintCellMode::BidAskBox => bid_ask(true),
    }
}

/// Paints one side cell in its column. A left column of a dual-column mode anchors at the
/// candle on its right edge and right-aligns its label; every other column anchors left. Returns
/// how far (device px) the fill and the printed label reach from the anchored edge.
fn push_side_cell(
    out: &mut FootprintLayerOut,
    cell: &SideCell,
    (left, right): (i32, i32),
    anchored_right: bool,
    row: CellRect,
    style: &FootprintTextStyle<'_>,
    text: Option<&FootprintTextStyle<'_>>,
) -> i32 {
    let width = (right - left).max(1);
    let fill_width = match cell.extent {
        Extent::Full => width,
        Extent::Proportional { value, peak } => profile_width(width, value, peak),
    };
    if fill_width > 0 && cell.fill.a() > 0 {
        let x = if anchored_right {
            right - fill_width
        } else {
            left
        };
        if matches!(cell.extent, Extent::Proportional { .. }) {
            // A volume bar: softer translucent fill inside a full-opacity 1 CSS px border in the
            // same `--positive` / `--negative` color with square corners.
            out.push(Prim::RoundRect {
                x: x as f32,
                y: row.top as f32,
                w: fill_width as f32,
                h: row.height as f32,
                radii: [0.0; 4],
                fill: cell.fill,
                border_width: style.bar_border,
                border_color: cell.fill.solid(),
            });
        } else {
            out.push(Prim::Rect {
                rect: IRect {
                    x,
                    y: row.top,
                    w: fill_width,
                    h: row.height,
                },
                color: cell.fill,
            });
        }
    }
    let Some(text) = text else {
        return fill_width;
    };
    // The label sits at the anchored edge in `--text-primary` (or the host text color) at every
    // fill, so a number keeps one color and one cached text raster at every volume. Only the
    // filled POC row sets its own contrast glyph.
    let label_width = (text_width(&cell.label, text) + 2.0 * text.pad).ceil() as i32;
    let color = cell.text_color.unwrap_or(style.fallback_color);
    let (x, align) = if anchored_right {
        (right as f32 - text.pad, TextAlign::Right)
    } else {
        (left as f32 + text.pad, TextAlign::Left)
    };
    push_cell_text(
        out,
        x,
        row.top as f32 + row.height as f32 / 2.0,
        align,
        width - text.pad as i32,
        row.height,
        cell.label.clone(),
        text,
        color,
        cell.strong,
    );
    fill_width.max(label_width).min(width)
}

/// The cluster's thin OHLC candle: a wick from high to low and a body from open to close.
fn push_cluster_candle(
    out: &mut FootprintLayerOut,
    ohlc: Ohlc,
    column: ClusterColumn,
    geometry: &RowGeometry<'_>,
) {
    push_candle(out, ohlc, column.candle_left, column.candle_width, geometry);
}

/// Device-px wick width for a candle body `width` px wide.
/// Matches `candles.rs` and `crosshair.rs` (`floor(hpr).max(1)`) so the footprint wick shares
/// the exact width and device-pixel columns of the vertical crosshair and ordinary candlesticks.
fn candle_wick(hpr: f64, width: i32) -> i32 {
    (hpr.floor() as i32).max(1).min(width.max(1))
}

fn push_candle(
    out: &mut FootprintLayerOut,
    ohlc: Ohlc,
    left: i32,
    width: i32,
    geometry: &RowGeometry<'_>,
) {
    let color = geometry.candle_color(ohlc);
    let wick = candle_wick(geometry.hpr, width);
    // Drop a body pixel when needed so the wick sits exactly on the body's center line.
    let width = if (width - wick) % 2 != 0 && width > wick {
        width - 1
    } else {
        width
    };
    let (high, low) = (geometry.y(ohlc.high), geometry.y(ohlc.low));
    out.push(Prim::Rect {
        rect: IRect {
            x: left + (width - wick) / 2,
            y: high.min(low),
            w: wick,
            h: (high - low).abs().max(1),
        },
        color,
    });
    let (open, close) = (geometry.y(ohlc.open), geometry.y(ohlc.close));
    out.push(Prim::Rect {
        rect: IRect {
            x: left,
            y: open.min(close),
            w: width.max(1),
            h: (open - close).abs().max(1),
        },
        color,
    });
}

/// One presented cluster: the candle, every row in the active cell mode, and the POC. The volume
/// modes fill the POC row; every other mode marks it with edge badges that avoid the candle.
fn push_bar_frame(
    out: &mut FootprintLayerOut,
    bar: &FootprintBar,
    column: ClusterColumn,
    geometry: &RowGeometry<'_>,
    style: &FootprintTextStyle<'_>,
    text: Option<&FootprintTextStyle<'_>>,
    poc_color: Color,
) {
    let visual = geometry.visual;
    if visual.show_range_strip {
        push_cluster_candle(out, Ohlc::of(bar), column, geometry);
    }
    let maxima = bar_volume_maxima(bar);
    let fill_poc = matches!(
        visual.cell_mode,
        FootprintCellMode::VolumeProfile | FootprintCellMode::VolumeBox
    );
    let badge = ((POC_BADGE_WIDTH + visual.poc_width - 1.0) * geometry.hpr)
        .round()
        .max(2.0) as i32;
    for level in &bar.levels {
        let (lower_price, upper_price) =
            footprint_row_price_bounds(geometry.aggregation, level.price, level.price);
        let (row, _) = row_cell(
            geometry.scale,
            geometry.base_value,
            geometry.vpr,
            lower_price,
            upper_price,
        );
        let poc = visual.show_poc && level.level == bar.poc_level;
        let text = text.filter(|text| !text.poc_only || level.level == bar.poc_level);
        let mut cells = row_cells(level, maxima, visual, style);
        if poc
            && fill_poc
            && let Some(cell) = cells[0].as_mut()
        {
            cell.fill = poc_color;
            cell.extent = Extent::Full;
            // The opaque yellow POC fill is the one fill `--text-primary` cannot read on in dark.
            if visual.text_color.is_none() {
                cell.text_color = Some(poc_color.contrast_srgb());
            }
        }
        let dual = column.second.is_some();
        let mut reaches = [None; 2];
        for ((cell, bounds), reach) in cells.iter().zip(column.columns()).zip(&mut reaches) {
            if let Some(cell) = cell {
                let anchored_right = dual && bounds == column.first;
                *reach = Some((
                    bounds,
                    anchored_right,
                    push_side_cell(out, cell, bounds, anchored_right, row, style, text),
                ));
            }
        }
        if poc && !fill_poc {
            push_poc_badges(out, &reaches, column, row, badge, poc_color);
        }
    }
}

/// Deterministic profile-width fraction (`~0.10..=0.76`) for a placeholder row so OHLC-only
/// history bars match the organic, tapered width rhythm of real footprint bars rather than
/// rendering as uniform full-column blocks.
fn placeholder_profile_fraction(
    ohlc: Ohlc,
    row: i64,
    first: i64,
    last: i64,
    column_index: usize,
) -> f64 {
    let span = (last - first).max(1) as f64;
    let body_mid = 0.5 * (ohlc.open + ohlc.close);
    let range = (ohlc.high - ohlc.low).abs().max(f64::EPSILON);
    let mid_t = ((body_mid - ohlc.low) / range).clamp(0.15, 0.85);
    let row_t = ((row - first) as f64 / span).clamp(0.0, 1.0);
    let dist = (row_t - mid_t).abs();
    let bell = (-6.5 * dist * dist).exp();

    // Deterministic splitmix64 hash seeded from the bar's OHLC + row + column so panning and
    // zooming never shift placeholder bar widths.
    let mut z = ohlc.open.to_bits()
        ^ ohlc.close.to_bits().rotate_left(17)
        ^ ohlc.high.to_bits().rotate_left(31)
        ^ (row as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ ((column_index as u64 + 1).wrapping_mul(0xbf58_476d_1ce4_e5b9));
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    let jitter = (z >> 40) as f64 / ((1u64 << 24) as f64);

    let envelope = 0.42 + 0.58 * bell;
    let raw = (0.16 + 0.60 * jitter) * envelope;
    raw.clamp(0.10, 0.76)
}

/// A history bar with OHLC but no order flow: its candle and an empty row grid over its range
/// in the active mode's columns, every cell a neutral tile printing `—`. In profile modes, rows
/// take varied, candle-anchored profile widths matching the silhouette of real footprint bars;
/// in box modes, rows fill their box column. There is no POC.
fn push_placeholder_frame(
    out: &mut FootprintLayerOut,
    ohlc: Ohlc,
    column: ClusterColumn,
    geometry: &RowGeometry<'_>,
    style: &FootprintTextStyle<'_>,
    text: Option<&FootprintTextStyle<'_>>,
) {
    if geometry.visual.show_range_strip {
        push_cluster_candle(out, ohlc, column, geometry);
    }
    // A placeholder has no POC, so POC-only frames print no placeholder text.
    let text = text.filter(|text| !text.poc_only);
    let Some((first, last)) = geometry.visible_rows(ohlc.low, ohlc.high) else {
        return;
    };
    let dual = column.second.is_some();
    let box_mode = matches!(
        geometry.visual.cell_mode,
        FootprintCellMode::BidAskBox | FootprintCellMode::VolumeBox
    );
    if last - first >= MAX_PLACEHOLDER_ROWS {
        let (top, bottom) = (geometry.row(last), geometry.row(first));
        for (left, right) in column.columns() {
            let full_w = (right - left).max(1);
            let w = if box_mode {
                full_w
            } else {
                ((f64::from(full_w) * 0.45).round() as i32).max(1)
            };
            let x = if dual && (left, right) == column.first {
                right - w
            } else {
                left
            };
            out.push(Prim::Rect {
                rect: IRect {
                    x,
                    y: top.top,
                    w,
                    h: (bottom.top + bottom.height - top.top).max(1),
                },
                color: style.cell_fill,
            });
        }
        return;
    }
    let dash_color = Some(with_alpha(style.fallback_color, PLACEHOLDER_TEXT_ALPHA));
    for row in first..=last {
        let cell = geometry.row(row);
        for (col_idx, bounds) in column.columns().enumerate() {
            let anchored_right = dual && bounds == column.first;
            let extent = if box_mode {
                Extent::Full
            } else {
                Extent::Proportional {
                    value: placeholder_profile_fraction(ohlc, row, first, last, col_idx),
                    peak: 1.0,
                }
            };
            let dash = SideCell {
                label: "—".to_string(),
                fill: style.cell_fill,
                extent,
                strong: false,
                text_color: dash_color,
            };
            push_side_cell(out, &dash, bounds, anchored_right, cell, style, text);
        }
    }
}

/// Zoomed-out cluster: a candle across the cluster width with the POC marked when it is known.
fn push_summary_candle(
    out: &mut FootprintLayerOut,
    ohlc: Ohlc,
    poc_price: Option<f64>,
    column: ClusterColumn,
    geometry: &RowGeometry<'_>,
    poc_color: Color,
) {
    let width = (column.right - column.left).max(1);
    push_candle(out, ohlc, column.left, width, geometry);
    let Some(poc_price) = poc_price.filter(|_| geometry.visual.show_poc) else {
        return;
    };
    out.push(Prim::Rect {
        rect: IRect {
            x: column.left,
            y: geometry.y(poc_price) - 1,
            w: width,
            h: ((geometry.visual.poc_width * geometry.vpr).round().max(1.0) as i32 + 1).max(2),
        },
        color: poc_color,
    });
}

/// Horizontal extent of a profile bar, linear in volume. Returns 0 when nothing draws.
fn profile_width(span: i32, volume: f64, peak: f64) -> i32 {
    if span <= 0 || peak <= 0.0 || volume <= 0.0 {
        return 0;
    }
    let fraction = (volume / peak).clamp(0.0, 1.0);
    ((f64::from(span) * fraction).round() as i32).clamp(1, span)
}

/// Single imbalances tint their cell; stacked runs are opaque so they read at every density.
fn imbalance_cell(color: Color, stacked: bool, visual: &crate::FootprintVisualOptions) -> Color {
    if stacked {
        color.solid()
    } else {
        with_alpha(color, opacity_alpha(visual.imbalance_opacity))
    }
}

/// A drawn value cell: its column bounds, whether it anchors at the right edge, and how far its
/// fill or label reaches from that edge in device px.
type CellReach = ((i32, i32), bool, i32);

/// Marks the point-of-control row with solid badges attached to the outer end of each column's
/// bar (or its number, when the number reaches farther), so a badge always touches the bar it
/// marks: on both sides in dual-column modes and at the bar's end in single-column modes. Badges
/// never cross the candle or the printed numbers.
fn push_poc_badges(
    out: &mut FootprintLayerOut,
    reaches: &[Option<CellReach>; 2],
    column: ClusterColumn,
    cell: CellRect,
    badge: i32,
    poc: Color,
) {
    let badge = badge.min(column.narrowest() / 4).max(1);
    for &((left, right), anchored_right, reach) in reaches.iter().flatten() {
        let x = if anchored_right {
            (right - reach - badge).max(left)
        } else {
            (left + reach).min(right - badge)
        };
        // Same primitive layer as the volume bars, so a badge inside a full-width bar's end stays
        // on top of it.
        out.push(Prim::RoundRect {
            x: x as f32,
            y: cell.top as f32,
            w: badge as f32,
            h: cell.height.max(1) as f32,
            radii: [0.0; 4],
            fill: poc,
            border_width: 0.0,
            border_color: poc,
        });
    }
}

fn text_width(text: &str, style: &FootprintTextStyle<'_>) -> f32 {
    text.chars().count() as f32 * GLYPH_ADVANCE * style.size
}

/// Prints a cell number at the style's size when it fits its cell; a number that would overflow
/// is left out rather than shrunk further or clipped.
#[allow(clippy::too_many_arguments)]
fn push_cell_text(
    out: &mut FootprintLayerOut,
    x: f32,
    y: f32,
    align: TextAlign,
    available_width: i32,
    available_height: i32,
    text: String,
    style: &FootprintTextStyle<'_>,
    color: Color,
    bold: bool,
) {
    // POC-only numbers are the one row printing in rows shorter than their glyphs; the rows
    // around them carry no text, so the glyphs may cross the row edges.
    if text_width(&text, style) + 2.0 > available_width as f32
        || (!style.poc_only && f64::from(available_height) < f64::from(style.size) * TEXT_HEIGHT)
    {
        return;
    }
    out.push(Prim::Text {
        x,
        y,
        text,
        color,
        size: style.size,
        family: style.family.to_string(),
        align,
        weight: if bold {
            style.strong_weight
        } else {
            style.weight
        },
        italic: false,
    });
}

/// Bar summary footer centered under the cluster's low row:
/// - Standard: `Δ delta` and `V volume` (2 lines)
/// - Extended: `Δ delta`, `delta%`, `V volume`, and `Σ cvd` (4 lines)
fn push_bar_summary(
    out: &mut FootprintLayerOut,
    bar: &FootprintBar,
    cvd: f64,
    lines: BarSummaryLines,
    column: ClusterColumn,
    geometry: &RowGeometry<'_>,
    style: &FootprintTextStyle<'_>,
) {
    let visual = geometry.visual;
    let delta_color = if bar.delta >= 0.0 {
        visual.positive_delta_color
    } else {
        style.negative_text
    }
    .solid();
    let cvd_color = if cvd >= 0.0 {
        visual.positive_delta_color
    } else {
        style.negative_text
    }
    .solid();
    let volume_color = visual.summary_text_color.unwrap_or(style.fallback_color);
    let rows: Vec<(String, Color, u16)> = match lines {
        BarSummaryLines::Extended([delta, pct, volume, cvd_text]) => vec![
            (delta, delta_color, style.strong_weight),
            (pct, delta_color, style.weight),
            (volume, volume_color, style.weight),
            (cvd_text, cvd_color, style.weight),
        ],
        BarSummaryLines::Standard([delta, volume]) => vec![
            (delta, delta_color, style.strong_weight),
            (volume, volume_color, style.weight),
        ],
    };
    push_summary_rows(out, bar.low, bar.high, column, geometry, style, rows);
}

/// The summary of a placeholder cluster: the same lines, every value `—` in the muted color.
fn push_placeholder_summary(
    out: &mut FootprintLayerOut,
    ohlc: Ohlc,
    column: ClusterColumn,
    geometry: &RowGeometry<'_>,
    style: &FootprintTextStyle<'_>,
) {
    let muted = with_alpha(style.fallback_color, PLACEHOLDER_TEXT_ALPHA);
    let rows = placeholder_summary_lines(geometry.visual.show_extended_summary)
        .into_iter()
        .map(|line| (line.to_string(), muted, style.weight))
        .collect();
    push_summary_rows(out, ohlc.low, ohlc.high, column, geometry, style, rows);
}

fn push_summary_rows(
    out: &mut FootprintLayerOut,
    low: f64,
    high: f64,
    column: ClusterColumn,
    geometry: &RowGeometry<'_>,
    style: &FootprintTextStyle<'_>,
    rows: Vec<(String, Color, u16)>,
) {
    let (low_price, _) = footprint_row_price_bounds(geometry.aggregation, low, high);
    let bottom = geometry.y(low_price) as f32;
    let line = style.size * SUMMARY_LINE as f32;
    let x = (column.left + column.right) as f32 / 2.0;
    let first = bottom + (SUMMARY_GAP * geometry.vpr).round() as f32 + line / 2.0;
    for (index, (text, color, weight)) in rows.into_iter().enumerate() {
        out.push(Prim::Text {
            x,
            y: first + index as f32 * line,
            text,
            color,
            size: style.size,
            family: style.family.to_string(),
            align: TextAlign::Center,
            weight,
            italic: false,
        });
    }
}

/// The tight cell format for columns too narrow for [`compact_volume`] at the minimum font:
/// thousands abbreviate (`1.5K`, `25K`), values from 10 drop their decimals, values from 1 keep
/// one, smaller values keep two without the leading zero (`.29`), and sizes below 0.01 read
/// `<.01` so a traded level never reads as nothing.
fn write_tight_volume(w: &mut impl core::fmt::Write, value: f64) {
    let absolute = value.abs();
    let sign = if value < 0.0 { "-" } else { "" };
    if absolute >= 999_500.0 {
        let units = absolute / 1_000_000.0;
        if units < 9.95 {
            let _ = write!(w, "{sign}{units:.1}M");
        } else {
            let _ = write!(w, "{sign}{units:.0}M");
        }
    } else if absolute >= 999.5 {
        let units = absolute / 1_000.0;
        if units < 9.95 {
            let _ = write!(w, "{sign}{units:.1}K");
        } else {
            let _ = write!(w, "{sign}{units:.0}K");
        }
    } else if absolute >= 9.95 {
        let _ = write!(w, "{value:.0}");
    } else if absolute >= 0.995 {
        let _ = write!(w, "{value:.1}");
    } else if absolute >= 0.01 {
        let mut tmp = StackTextBuf::new();
        let _ = write!(tmp, "{absolute:.2}");
        let _ = write!(w, "{sign}{}", tmp.as_str().trim_start_matches('0'));
    } else if absolute > 0.0 {
        let _ = write!(w, "{sign}<.01");
    } else {
        let _ = w.write_str("0");
    }
}

fn tight_volume_char_len(value: f64) -> usize {
    let mut buf = StackTextBuf::new();
    write_tight_volume(&mut buf, value);
    buf.as_str().chars().count()
}

pub(super) fn tight_volume(value: f64) -> String {
    let mut out = String::with_capacity(8);
    write_tight_volume(&mut out, value);
    out
}

fn write_compact_volume(w: &mut impl core::fmt::Write, value: f64) {
    let absolute = value.abs();
    // Whole sizes below 100K print exactly: "1195" is no wider than "1.2K".
    if value.fract().abs() < 1e-9 && absolute < 100_000.0 {
        let _ = write!(w, "{value:.0}");
    } else if absolute >= 1_000_000.0 {
        let _ = write!(w, "{:.1}M", value / 1_000_000.0);
    } else if absolute >= 1_000.0 {
        let _ = write!(w, "{:.1}K", value / 1_000.0);
    } else if absolute >= 10.0 {
        let _ = write!(w, "{value:.1}");
    } else if absolute >= 0.01 {
        let _ = write!(w, "{value:.2}");
    } else {
        // Fractional crypto sizes: two significant digits, so a traded level never reads "0.00".
        let decimals = (1.0 - absolute.log10().floor()).clamp(2.0, 8.0) as usize;
        let mut tmp = StackTextBuf::new();
        let _ = write!(tmp, "{value:.decimals$}");
        let _ = w.write_str(tmp.as_str().trim_end_matches('0').trim_end_matches('.'));
    }
}

fn compact_volume_char_len(value: f64) -> usize {
    let mut buf = StackTextBuf::new();
    write_compact_volume(&mut buf, value);
    buf.as_str().chars().count()
}

pub(super) fn compact_volume(value: f64) -> String {
    let mut out = String::with_capacity(10);
    write_compact_volume(&mut out, value);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cluster_candles_stay_symmetric_at_fractional_device_pixel_ratios() {
        // At 1.25 the rounded 6 px body and 1 px wick left the body a pixel wider on one side,
        // and an odd remainder made one value column a pixel wider than the other.
        for hpr in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0] {
            for spacing in [40.0, 57.3, 61.0, 88.8, 120.0, 151.7] {
                for x in [100.0, 100.4, 233.7] {
                    for mode in [
                        FootprintCellMode::BidAskProfile,
                        FootprintCellMode::DeltaProfile,
                    ] {
                        let column = ClusterColumn::new(x, spacing, hpr, mode);
                        let wick = candle_wick(hpr, column.candle_width);
                        let crosshair_x = (x * hpr).round() as i32;
                        let expected_wick_left = crosshair_x - wick / 2;
                        assert_eq!(
                            (column.candle_width - wick) % 2,
                            0,
                            "{hpr} {spacing} {x} {mode:?}"
                        );
                        // Zoomed-out summary candle wick must always share the crosshair column.
                        let summary_w = (column.right - column.left).max(1);
                        let summary_wick = candle_wick(hpr, summary_w);
                        let summary_w_adj =
                            if (summary_w - summary_wick) % 2 != 0 && summary_w > summary_wick {
                                summary_w - 1
                            } else {
                                summary_w
                            };
                        assert_eq!(
                            column.left + (summary_w_adj - summary_wick) / 2,
                            crosshair_x - summary_wick / 2,
                            "{hpr} {spacing} {x} {mode:?}: summary candle wick aligns with crosshair"
                        );
                        if let Some(second) = column.second {
                            let first = column.first;
                            assert_eq!(first.1 - first.0, second.1 - second.0, "{hpr} {spacing}");
                            assert_eq!(
                                column.candle_left - first.1,
                                second.0 - (column.candle_left + column.candle_width),
                                "{hpr} {spacing}: equal gaps around the candle"
                            );
                            assert_eq!(
                                column.candle_left + (column.candle_width - wick) / 2,
                                expected_wick_left,
                                "{hpr} {spacing} {x} {mode:?}: dual-column footprint wick must land on exact crosshair column"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn fitted_cell_fonts_hold_steady_while_row_height_drifts() {
        // Autoscale moves the row height a fraction of a pixel per pan frame; the printed size,
        // and with it every cached text raster, must not change with it.
        let sizes: Vec<f64> = (0..20)
            .map(|step| fitted_cell_size(11.2 + f64::from(step) * 0.02, 12.0, 1.5))
            .collect();
        assert!(sizes.iter().all(|size| *size == 13.0), "{sizes:?}");
        assert_eq!(
            fitted_cell_size(40.0, 10.0, 1.5),
            15.0,
            "capped at the font"
        );
        for vpr in [1.0, 1.25, 1.5, 2.0] {
            for row in [9.0, 10.0, 11.7, 14.3, 20.0] {
                let size = fitted_cell_size(row, 12.0, vpr);
                assert_eq!(size.fract(), 0.0, "whole device px");
                assert!(
                    size / vpr * TEXT_HEIGHT + DETAIL_ROW_PADDING <= row,
                    "{row} @ {vpr} -> {size}"
                );
            }
        }
    }

    #[test]
    fn tight_volume_drops_decimals_and_abbreviates_before_text_is_hidden() {
        assert_eq!(tight_volume(55.9), "56");
        assert_eq!(tight_volume(-14.4), "-14");
        assert_eq!(tight_volume(4.16), "4.2");
        assert_eq!(tight_volume(0.29), ".29");
        assert_eq!(tight_volume(-0.06), "-.06");
        assert_eq!(tight_volume(0.0035), "<.01");
        assert_eq!(tight_volume(1_195.0), "1.2K");
        assert_eq!(tight_volume(25_269.0), "25K");
        assert_eq!(tight_volume(1_500_000.0), "1.5M");
        for value in [
            0.0035, 0.29, 9.96, 55.9, 999.7, 1_195.0, 25_269.0, 250_000.0,
        ] {
            assert!(
                tight_volume(value).chars().count() <= compact_volume(value).chars().count(),
                "{value}"
            );
        }
    }

    #[test]
    fn volume_rows_take_the_delta_hue_or_the_unclassified_color() {
        let neutral = Color::rgb(1, 2, 3);
        let blue = Color::rgb(0, 0, 220);
        let mut visual = crate::FootprintVisualOptions::default();
        let level = |delta: f64| FootprintLevel {
            total_volume: 10.0,
            delta,
            ..FootprintLevel::default()
        };
        assert_eq!(
            volume_hue(&level(4.0), &visual, neutral),
            visual.positive_delta_color
        );
        assert_eq!(
            volume_hue(&level(-4.0), &visual, neutral),
            visual.negative_delta_color
        );
        assert_eq!(volume_hue(&level(0.0), &visual, neutral), neutral);
        visual.unclassified_color = Some(blue);
        assert_eq!(volume_hue(&level(0.0), &visual, neutral), blue);
    }

    #[test]
    fn box_shades_climb_with_volume_and_empty_boxes_are_the_tile() {
        let tile = Color::rgb(9, 9, 9);
        let hue = Color::rgb(200, 0, 0);
        assert_eq!(box_shade(hue, 0.0, 10.0, 0.67, tile), tile);
        let light = box_shade(hue, 1.0, 10.0, 0.67, tile);
        let heavy = box_shade(hue, 10.0, 10.0, 0.67, tile);
        assert!(light.a() < heavy.a());
        assert_eq!(heavy.a(), opacity_alpha(0.67));
    }

    #[test]
    fn compact_volume_never_rounds_a_traded_size_to_zero() {
        assert_eq!(compact_volume(0.003), "0.003");
        assert_eq!(compact_volume(0.00042), "0.00042");
        assert_eq!(compact_volume(-0.0051), "-0.0051");
        assert_eq!(compact_volume(0.16), "0.16");
        assert_eq!(compact_volume(4.01), "4.01");
        assert_eq!(compact_volume(26.4), "26.4");
        assert_eq!(compact_volume(70.0), "70");
        assert_eq!(compact_volume(1_195.0), "1195");
        assert_eq!(compact_volume(-25_269.0), "-25269");
        assert_eq!(compact_volume(1_500.5), "1.5K");
        assert_eq!(compact_volume(250_000.0), "250.0K");
        assert_eq!(compact_volume(1_500_000.0), "1.5M");
    }

    #[test]
    fn the_bar_summary_reserves_nothing_when_off_or_the_pane_is_too_short() {
        let visual = crate::FootprintVisualOptions::default();
        let height = footprint_summary_height(&visual, 600.0);
        assert_eq!(
            height,
            (SUMMARY_GAP + 2.0 * visual.font_size * SUMMARY_FONT * SUMMARY_LINE).ceil()
        );
        assert_eq!(footprint_summary_height(&visual, height * 3.0), 0.0);
        let off = crate::FootprintVisualOptions {
            show_bar_summary: false,
            ..visual
        };
        assert_eq!(footprint_summary_height(&off, 600.0), 0.0);
    }

    #[test]
    fn extended_summary_reserves_four_lines_and_formats_delta_pct_and_cvd() {
        let visual = crate::FootprintVisualOptions {
            show_extended_summary: true,
            ..crate::FootprintVisualOptions::default()
        };
        let height = footprint_summary_height(&visual, 600.0);
        assert_eq!(
            height,
            (SUMMARY_GAP + 4.0 * visual.font_size * SUMMARY_FONT * SUMMARY_LINE).ceil()
        );
        let bar = FootprintBar {
            open: 100.0,
            high: 102.0,
            low: 99.0,
            close: 101.0,
            bid_volume: 25.0,
            ask_volume: 75.0,
            total_volume: 100.0,
            delta: 50.0,
            poc_level: 100,
            poc_price: 100.0,
            ..FootprintBar::default()
        };
        let lines = extended_summary_lines(&bar, 250.0);
        assert_eq!(lines, ["Δ 50", "+50%", "V 100", "Σ 250"]);
    }

    #[test]
    fn stacked_imbalance_zones_extracts_contiguous_ask_and_bid_runs() {
        let level = |price: f64, stacked_ask: bool, stacked_bid: bool| FootprintLevel {
            level: price as i64,
            price,
            bid_volume: 10.0,
            ask_volume: 10.0,
            total_volume: 20.0,
            bid_imbalance: stacked_bid,
            ask_imbalance: stacked_ask,
            stacked_bid_imbalance: stacked_bid,
            stacked_ask_imbalance: stacked_ask,
            ..FootprintLevel::default()
        };
        let bar = FootprintBar {
            open: 100.0,
            high: 105.0,
            low: 100.0,
            close: 104.0,
            levels: vec![
                level(100.0, true, false),
                level(101.0, true, false),
                level(102.0, true, false),
                level(103.0, false, false),
                level(104.0, false, true),
                level(105.0, false, true),
            ],
            ..FootprintBar::default()
        };
        let zones = stacked_imbalance_zones(&bar, 1.0);
        assert_eq!(zones, vec![(true, 99.5, 102.5), (false, 103.5, 105.5)]);
    }

    #[test]
    fn zero_alloc_volume_width_probes_match_formatted_strings() {
        for value in [
            0.0,
            -0.0,
            0.00042,
            -0.0051,
            0.0099,
            0.01,
            0.29,
            -0.06,
            0.995,
            4.16,
            9.95,
            55.9,
            -14.4,
            999.5,
            1_195.0,
            -25_269.0,
            99_999.0,
            250_000.0,
            999_500.0,
            1_500_000.0,
            -12_345_678.0,
        ] {
            assert_eq!(
                compact_volume_char_len(value),
                compact_volume(value).chars().count(),
                "compact {value}"
            );
            assert_eq!(
                tight_volume_char_len(value),
                tight_volume(value).chars().count(),
                "tight {value}"
            );
        }
    }

    #[test]
    fn naked_poc_survives_price_gap_between_subsequent_bars() {
        use crate::footprint::{
            AggressorSide, FootprintBarAggregation, FootprintImbalanceOptions,
            FootprintSeriesOptions, FootprintTrade,
        };

        let mut chart = ChartEngine::new(900.0, 500.0, 1.0);
        let mut options = FootprintSeriesOptions::default();
        options.aggregation.tick_size = 0.5;
        options.aggregation.ticks_per_row = 1;
        options.aggregation.bars = FootprintBarAggregation::Time {
            interval_micros: 60_000_000,
            anchor_micros: 0,
        };
        options.aggregation.imbalance = FootprintImbalanceOptions::default();
        options.visual.show_naked_pocs = true;
        options.visual.show_unfinished_auctions = true;
        options.visual.show_stacked_imbalance_zones = true;
        options.visual.show_extended_summary = true;
        let fp = chart.add_footprint_series(options).unwrap();

        let make_trade =
            |timestamp_micros: i64, price: f64, volume: f64, aggressor| FootprintTrade {
                timestamp_micros,
                price,
                volume,
                aggressor,
                bid: None,
                ask: None,
                sequence: None,
                trade_id: None,
                conditions: 0,
                session_id: None,
            };

        // Bar 0: POC at 103.5. Bar 1 trades [100, 102]. Bar 2 gaps up to [105, 107].
        // Suffix [min_low, max_high] = [100, 107] contains 103.5, yet NO bar traded 103.5!
        let trades = vec![
            make_trade(60_000_000, 103.5, 50.0, AggressorSide::Buy),
            make_trade(120_000_000, 100.0, 5.0, AggressorSide::Sell),
            make_trade(120_000_001, 102.0, 5.0, AggressorSide::Buy),
            make_trade(180_000_000, 105.0, 5.0, AggressorSide::Buy),
            make_trade(180_000_001, 107.0, 5.0, AggressorSide::Buy),
        ];
        chart.set_footprint_trades(fp, trades).unwrap();
        chart.fit_footprint_viewport();
        let frame_a = chart.build_frame();
        let has_dashed_poc = frame_a.panes[0].main.iter().any(|prim| {
            matches!(
                prim,
                Prim::HLine {
                    style: LineStyle::Dashed,
                    ..
                }
            )
        });
        assert!(
            has_dashed_poc,
            "naked POC at 103.5 must survive a gap between [100,102] and [105,107]"
        );

        // Rebuilding with populated sealed merge cache produces bit-for-bit identical primitives.
        chart.invalidate_frame_all();
        let frame_b = chart.build_frame();
        assert_eq!(frame_a.panes[0].main, frame_b.panes[0].main);
    }
}
