//! Multi-series data layer. Port of the merged-time-point concept from `src/model/data-layer.ts`,
//! restructured for our SoA storage.
//!
//! The horizontal axis is indexed by position in the **union** of every series' timestamps
//! (the "merged time points"). Each series maps its own data onto those indices; a series with
//! no point at a given index is simply absent there (whitespace). This is what lets a price
//! series and a volume series — or a candlestick and a moving-average overlay — share one time
//! scale even when their sample sets differ.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::OnceLock;

use crate::TimePointIndex;
use crate::helpers::algorithms::lower_bound;
use crate::model::data_validation::is_whitespace_values;
use crate::model::lod::LodPyramid;
use crate::model::plot_list::{PlotList, PlotListView, PlotValueIndex, PlotValues};

/// Opaque chart-local series identity. It is deliberately not a storage position: removed
/// identities are never reused, while their storage slots are.
pub type SeriesId = u32;

/// Recoverable result of resolving a consumer-provided series identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeriesIdError {
    Unknown(SeriesId),
    Stale(SeriesId),
}

/// Per-data-item color channels (reference data-item colors, model/series-bar-colorer.ts). `Body` is
/// the candle/bar body color, the line/area stroke (reference `lineColor` on area items) and point
/// marker, and the histogram column color; `Wick`/`Border` are the candlestick parts
/// (`wickColor`/`borderColor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointColorChannel {
    Body = 0,
    Wick = 1,
    Border = 2,
}

/// Number of [`PointColorChannel`] slots carried per row.
pub const POINT_COLOR_CHANNELS: usize = 3;

/// A `0` entry in a present channel means "no override at this row" (a fully transparent color
/// is not renderable, so 0 is reserved as the absent marker).
pub const POINT_COLOR_ABSENT: u32 = 0;

/// Read-only per-row color columns resolved once from an opaque series identity. Frame builders
/// keep this view across their row loop so identity lookup never becomes per-point work.
#[derive(Clone, Copy)]
pub struct PointColors<'a> {
    channels: [&'a [u32]; POINT_COLOR_CHANNELS],
}

impl PointColors<'_> {
    pub fn color(self, channel: PointColorChannel, row: usize) -> Option<u32> {
        let channel = self.channels[channel as usize];
        if channel.is_empty() {
            return None;
        }
        channel
            .get(row)
            .copied()
            .filter(|&color| color != POINT_COLOR_ABSENT)
    }
}

enum SeriesValues {
    Single(Vec<f64>),
    Ohlc([Vec<f64>; 4]),
}

impl SeriesValues {
    fn len(&self) -> usize {
        match self {
            Self::Single(values) => values.len(),
            Self::Ohlc(values) => values[0].len(),
        }
    }

    fn view(&self) -> PlotValues<'_> {
        match self {
            Self::Single(values) => PlotValues::Single(values),
            Self::Ohlc(values) => {
                PlotValues::Ohlc([&values[0], &values[1], &values[2], &values[3]])
            }
        }
    }

    fn columns(&self) -> [&[f64]; 4] {
        match self {
            Self::Single(values) => [values, values, values, values],
            Self::Ohlc(values) => [&values[0], &values[1], &values[2], &values[3]],
        }
    }

    fn row(&self, row: usize) -> [f64; 4] {
        match self {
            Self::Single(values) => [values[row]; 4],
            Self::Ohlc(values) => [
                values[0][row],
                values[1][row],
                values[2][row],
                values[3][row],
            ],
        }
    }

    fn set_row(&mut self, row: usize, values: [f64; 4]) {
        if values.iter().all(|&value| value == values[0]) {
            match self {
                Self::Single(column) => column[row] = values[0],
                Self::Ohlc(columns) => {
                    for (column, value) in columns.iter_mut().zip(values) {
                        column[row] = value;
                    }
                }
            }
        } else {
            self.ensure_ohlc();
            let Self::Ohlc(columns) = self else {
                unreachable!()
            };
            for (column, value) in columns.iter_mut().zip(values) {
                column[row] = value;
            }
        }
    }

    fn push(&mut self, values: [f64; 4]) {
        if values.iter().all(|&value| value == values[0]) {
            match self {
                Self::Single(column) => column.push(values[0]),
                Self::Ohlc(columns) => {
                    for (column, value) in columns.iter_mut().zip(values) {
                        column.push(value);
                    }
                }
            }
        } else {
            self.ensure_ohlc();
            let Self::Ohlc(columns) = self else {
                unreachable!()
            };
            for (column, value) in columns.iter_mut().zip(values) {
                column.push(value);
            }
        }
    }

    fn insert(&mut self, row: usize, values: [f64; 4]) {
        if values.iter().all(|&value| value == values[0]) {
            match self {
                Self::Single(column) => column.insert(row, values[0]),
                Self::Ohlc(columns) => {
                    for (column, value) in columns.iter_mut().zip(values) {
                        column.insert(row, value);
                    }
                }
            }
        } else {
            self.ensure_ohlc();
            let Self::Ohlc(columns) = self else {
                unreachable!()
            };
            for (column, value) in columns.iter_mut().zip(values) {
                column.insert(row, value);
            }
        }
    }

    fn truncate(&mut self, len: usize) {
        match self {
            Self::Single(values) => values.truncate(len),
            Self::Ohlc(values) => values.iter_mut().for_each(|column| column.truncate(len)),
        }
    }

    fn drain_front(&mut self, count: usize) {
        match self {
            Self::Single(values) => {
                values.drain(..count);
            }
            Self::Ohlc(values) => {
                for column in values {
                    column.drain(..count);
                }
            }
        }
    }

    fn ensure_ohlc(&mut self) {
        if let Self::Single(values) = self {
            let values = std::mem::take(values);
            *self = Self::Ohlc([values.clone(), values.clone(), values.clone(), values]);
        }
    }

    fn logical_bytes(&self) -> usize {
        self.len()
            * std::mem::size_of::<f64>()
            * if matches!(self, Self::Single(_)) {
                1
            } else {
                4
            }
    }

    fn capacity_bytes(&self) -> usize {
        match self {
            Self::Single(values) => values.capacity() * std::mem::size_of::<f64>(),
            Self::Ohlc(values) => values
                .iter()
                .map(|column| column.capacity() * std::mem::size_of::<f64>())
                .sum(),
        }
    }
}

struct RawSeries {
    times: Vec<i64>,
    /// Indicator outputs share a contiguous source-time range by identity instead of retaining
    /// another timestamp column. Ordinary host series keep owned times.
    time_alias: Option<TimeAlias>,
    values: SeriesValues,
    /// Per-row color overrides indexed by `PointColorChannel`. Each channel is either empty
    /// (absent for the whole series) or aligned 1:1 with `times`; kept in lockstep with the
    /// value columns across set_data/update so plot rows (which mirror raw rows) stay aligned.
    point_colors: [Vec<u32>; POINT_COLOR_CHANNELS],
    /// Custom series (plugin platform Phase C-c): their values live host-side, so the rows
    /// here carry times only (whitespace-style) — yet they still mark real bars for the
    /// time-scale base index (the reference's custom plot rows carry values, so they count in
    /// `_getBaseIndex`).
    rows_count_as_data: bool,
    /// Rebuilt against merged indices; keys are positions in `merged_times`.
    plot: PlotList,
    /// Compact endpoint and extrema source-row identities used only for dense viewport queries.
    lod: LodPyramid,
    last_lod_update_nodes: usize,
    /// Changes on every accepted mutation of this series' canonical rows. Derived-data
    /// runtimes use it to reject incremental continuation from stale source state.
    generation: u64,
}

#[derive(Clone, Copy)]
struct TimeAlias {
    source: SeriesId,
    offset: usize,
    len: usize,
}

impl RawSeries {
    fn empty() -> Self {
        Self {
            times: Vec::new(),
            time_alias: None,
            values: SeriesValues::Single(Vec::new()),
            point_colors: [vec![], vec![], vec![]],
            rows_count_as_data: false,
            plot: PlotList::new(),
            lod: LodPyramid::default(),
            last_lod_update_nodes: 0,
            generation: 0,
        }
    }

    fn rebuild_lod(&mut self) {
        self.lod.rebuild(self.values.view());
        self.last_lod_update_nodes = self.lod.node_count();
    }

    fn rebuild_lod_range(&mut self, affected: Range<usize>) {
        self.last_lod_update_nodes = self
            .lod
            .rebuild_range(self.values.view(), affected)
            .nodes_updated;
    }
}

#[derive(Default)]
pub struct DataLayer {
    series: Vec<RawSeries>,
    live_slots: HashMap<SeriesId, usize>,
    free_slots: Vec<usize>,
    next_series_id: SeriesId,
    merged_times: Vec<i64>,
    merged_times_scratch: Vec<i64>,
    /// Changes only when the merged timestamp sequence changes. Value-only current-bar updates
    /// leave it untouched, so time-derived consumers can distinguish them without rescanning.
    time_points_generation: u64,
    /// Old union for the current owner transaction, captured only when a rebuild actually changes
    /// logical indices and consumed when the owner synchronizes the final time scale.
    merged_time_rebase_source: Option<Vec<i64>>,
    capture_merged_time_rebase: bool,
    /// Inclusive whole-second visibility boundary supplied by the chart replay clock. Canonical
    /// rows remain retained; merged indices and public/derived views expose only this prefix.
    time_cutoff: Option<i64>,
}

/// Piecewise-linear old-to-new logical-index mapping through timestamps present in both unions.
/// Exact common timestamps remain exact, while anchors outside the common extent extrapolate with
/// slope one. The data layer creates this only for a transaction that rebuilt the merged union.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergedTimeMapping {
    common_indices: Vec<(usize, usize)>,
}

impl MergedTimeMapping {
    fn between(old: &[i64], new: &[i64]) -> Self {
        let mut common_indices = Vec::new();
        let (mut old_index, mut new_index) = (0, 0);
        while old_index < old.len() && new_index < new.len() {
            match old[old_index].cmp(&new[new_index]) {
                std::cmp::Ordering::Less => old_index += 1,
                std::cmp::Ordering::Greater => new_index += 1,
                std::cmp::Ordering::Equal => {
                    let current = (old_index, new_index);
                    if common_indices.len() >= 2 {
                        let a: (usize, usize) = common_indices[common_indices.len() - 2];
                        let b: (usize, usize) = common_indices[common_indices.len() - 1];
                        let ab_old = (b.0 - a.0) as u128;
                        let ab_new = (b.1 - a.1) as u128;
                        let bc_old = (current.0 - b.0) as u128;
                        let bc_new = (current.1 - b.1) as u128;
                        if ab_old * bc_new == ab_new * bc_old {
                            *common_indices.last_mut().expect("two breakpoints exist") = current;
                        } else {
                            common_indices.push(current);
                        }
                    } else {
                        common_indices.push(current);
                    }
                    old_index += 1;
                    new_index += 1;
                }
            }
        }
        if common_indices.is_empty()
            || common_indices
                .iter()
                .all(|&(old_index, new_index)| old_index == new_index)
        {
            common_indices.clear();
        }
        Self { common_indices }
    }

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
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DataLayerMemoryUsage {
    pub rows: usize,
    pub owned_time_bytes: usize,
    pub canonical_value_bytes: usize,
    pub plot_index_bytes: usize,
    pub merged_time_bytes: usize,
    pub point_color_bytes: usize,
    pub autoscale_cache_bytes: usize,
    pub lod_bytes: usize,
    pub scratch_capacity_bytes: usize,
    pub allocated_capacity_bytes: usize,
    pub aligned_series: usize,
    pub dense_index_series: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SeriesMemoryUsage {
    pub rows: usize,
    pub owned_time_bytes: usize,
    pub canonical_value_bytes: usize,
    pub plot_index_bytes: usize,
    pub point_color_bytes: usize,
    pub lod_bytes: usize,
    pub aligned_time_view: bool,
    pub dense_index_view: bool,
}

impl DataLayerMemoryUsage {
    pub fn logical_payload_bytes(self) -> usize {
        self.owned_time_bytes
            + self.canonical_value_bytes
            + self.plot_index_bytes
            + self.merged_time_bytes
            + self.point_color_bytes
            + self.autoscale_cache_bytes
            + self.lod_bytes
    }
}

impl DataLayer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn time_cutoff(&self) -> Option<i64> {
        self.time_cutoff
    }

    /// Set the inclusive replay visibility boundary without deleting canonical rows.
    pub fn set_time_cutoff(&mut self, cutoff: Option<i64>) -> bool {
        if self.time_cutoff == cutoff {
            return false;
        }
        self.time_cutoff = cutoff;
        self.rebuild_merged();
        self.reindex_all();
        true
    }

    fn visible_len(&self, times: &[i64]) -> usize {
        self.time_cutoff.map_or(times.len(), |cutoff| {
            times.partition_point(|&time| time <= cutoff)
        })
    }

    /// Owned canonical timelines, including rows hidden by the replay cutoff. Aligned indicator
    /// outputs share their source's times and add nothing.
    fn owned_times(&self) -> impl Iterator<Item = &[i64]> + '_ {
        self.live_slots
            .values()
            .map(|&slot| &self.series[slot])
            .filter(|series| series.time_alias.is_none())
            .map(|series| series.times.as_slice())
    }

    /// Oldest canonical timestamp strictly after `time`, ignoring the replay cutoff.
    pub fn canonical_time_after(&self, time: i64) -> Option<i64> {
        self.owned_times()
            .filter_map(|times| times.get(times.partition_point(|&t| t <= time)).copied())
            .min()
    }

    /// Newest canonical timestamp strictly before `time`, ignoring the replay cutoff.
    pub fn canonical_time_before(&self, time: i64) -> Option<i64> {
        self.owned_times()
            .filter_map(|times| {
                times[..times.partition_point(|&t| t < time)]
                    .last()
                    .copied()
            })
            .max()
    }

    /// Oldest and newest canonical timestamps, ignoring the replay cutoff.
    pub fn canonical_time_bounds(&self) -> Option<(i64, i64)> {
        let first = self
            .owned_times()
            .filter_map(|t| t.first().copied())
            .min()?;
        let last = self.owned_times().filter_map(|t| t.last().copied()).max()?;
        Some((first, last))
    }

    /// Start an owner-level market-data transaction. This is allocation-free until a merged-union
    /// rebuild changes the sequence; tail appends and value-only replacements therefore stay free.
    pub fn begin_merged_time_transaction(&mut self) {
        self.capture_merged_time_rebase = true;
    }

    /// Finish the owner transaction against its final merged union.
    pub fn take_merged_time_mapping(&mut self) -> Option<MergedTimeMapping> {
        self.capture_merged_time_rebase = false;
        let old = self.merged_time_rebase_source.take()?;
        Some(MergedTimeMapping::between(&old, &self.merged_times))
    }

    pub fn add_series(&mut self) -> SeriesId {
        let id = self.next_series_id;
        self.next_series_id = self
            .next_series_id
            .checked_add(1)
            .expect("series identity space exhausted");
        let slot = if let Some(slot) = self.free_slots.pop() {
            self.series[slot] = RawSeries::empty();
            slot
        } else {
            self.series.push(RawSeries::empty());
            self.series.len() - 1
        };
        self.live_slots.insert(id, slot);
        id
    }

    pub fn series_count(&self) -> usize {
        self.live_slots.len()
    }

    /// Allocated storage slots, exposed for bounded-storage diagnostics.
    pub fn slot_count(&self) -> usize {
        self.series.len()
    }

    pub fn memory_usage(&self) -> DataLayerMemoryUsage {
        let mut usage = DataLayerMemoryUsage {
            merged_time_bytes: self.merged_times.len() * std::mem::size_of::<i64>(),
            scratch_capacity_bytes: self.merged_times_scratch.capacity()
                * std::mem::size_of::<i64>()
                + self
                    .merged_time_rebase_source
                    .as_ref()
                    .map_or(0, |times| times.capacity() * std::mem::size_of::<i64>()),
            ..DataLayerMemoryUsage::default()
        };
        for &slot in self.live_slots.values() {
            let series = &self.series[slot];
            usage.rows += series.values.len();
            usage.owned_time_bytes += series.times.len() * std::mem::size_of::<i64>();
            usage.canonical_value_bytes += series.values.logical_bytes();
            usage.plot_index_bytes += series.plot.index_bytes();
            usage.point_color_bytes += series
                .point_colors
                .iter()
                .map(|colors| colors.len() * std::mem::size_of::<u32>())
                .sum::<usize>();
            usage.autoscale_cache_bytes += series.plot.cache_payload_bytes();
            usage.lod_bytes += series.lod.logical_bytes();
            usage.allocated_capacity_bytes += series.times.capacity() * std::mem::size_of::<i64>()
                + series.values.capacity_bytes()
                + series.plot.index_capacity_bytes()
                + series.lod.capacity_bytes()
                + series
                    .point_colors
                    .iter()
                    .map(|colors| colors.capacity() * std::mem::size_of::<u32>())
                    .sum::<usize>();
            usage.aligned_series += usize::from(series.time_alias.is_some());
            usage.dense_index_series += usize::from(series.plot.is_dense());
        }
        usage.allocated_capacity_bytes += self.merged_times.capacity() * std::mem::size_of::<i64>()
            + usage.scratch_capacity_bytes;
        usage
    }

    pub fn series_memory_usage(&self, id: SeriesId) -> Option<SeriesMemoryUsage> {
        let slot = self.series_slot(id)?;
        let series = &self.series[slot];
        Some(SeriesMemoryUsage {
            rows: series.values.len(),
            owned_time_bytes: series.times.len() * std::mem::size_of::<i64>(),
            canonical_value_bytes: series.values.logical_bytes(),
            plot_index_bytes: series.plot.index_bytes(),
            point_color_bytes: series
                .point_colors
                .iter()
                .map(|colors| colors.len() * std::mem::size_of::<u32>())
                .sum(),
            lod_bytes: series.lod.logical_bytes(),
            aligned_time_view: series.time_alias.is_some(),
            dense_index_view: series.plot.is_dense(),
        })
    }

    /// Current storage position for a live opaque id.
    pub fn series_slot(&self, id: SeriesId) -> Option<usize> {
        self.live_slots.get(&id).copied()
    }

    pub fn validate_series_id(&self, id: SeriesId) -> Result<(), SeriesIdError> {
        if self.live_slots.contains_key(&id) {
            Ok(())
        } else if id < self.next_series_id {
            Err(SeriesIdError::Stale(id))
        } else {
            Err(SeriesIdError::Unknown(id))
        }
    }

    fn materialize_time_alias(&mut self, id: SeriesId) -> Option<usize> {
        let slot = self.series_slot(id)?;
        if self.series[slot].time_alias.is_some() {
            let times = self.series_times_by_slot(slot)?.to_vec();
            self.series[slot].times = times;
            self.series[slot].time_alias = None;
        }
        Some(slot)
    }

    /// Release a live series and make its storage reusable. Returns false for unknown/stale ids.
    pub fn remove_series(&mut self, id: SeriesId) -> bool {
        let dependents = self
            .live_slots
            .iter()
            .filter_map(|(&candidate, &slot)| {
                (candidate != id
                    && self.series[slot]
                        .time_alias
                        .is_some_and(|alias| alias.source == id))
                .then_some(candidate)
            })
            .collect::<Vec<_>>();
        for dependent in dependents {
            self.materialize_time_alias(dependent);
        }
        let Some(slot) = self.live_slots.remove(&id) else {
            return false;
        };
        self.series[slot] = RawSeries::empty();
        self.free_slots.push(slot);
        self.rebuild_merged();
        self.reindex_all();
        true
    }

    /// Union of all series' timestamps, sorted ascending (the time-scale points).
    pub fn merged_times(&self) -> &[i64] {
        &self.merged_times
    }

    /// Monotonic identity for the complete merged timestamp sequence.
    pub fn time_points_generation(&self) -> u64 {
        self.time_points_generation
    }

    /// Plot data for a live series. Unknown/stale ids safely read as an empty plot; callers that
    /// need to distinguish that case use [`Self::try_plot`].
    pub fn plot(&self, id: SeriesId) -> PlotListView<'_> {
        self.try_plot(id).unwrap_or_else(|| {
            static EMPTY: OnceLock<PlotList> = OnceLock::new();
            PlotListView::new(EMPTY.get_or_init(PlotList::new), PlotValues::Single(&[]))
        })
    }

    /// Plot data for a live series, or `None` for an unknown/stale id.
    pub fn try_plot(&self, id: SeriesId) -> Option<PlotListView<'_>> {
        let slot = self.series_slot(id)?;
        let series = &self.series[slot];
        Some(PlotListView::with_lod(
            &series.plot,
            series.values.view(),
            &series.lod,
        ))
    }

    pub fn min_max_on_range_cached(
        &mut self,
        id: SeriesId,
        start: TimePointIndex,
        end: TimePointIndex,
        plots: &[PlotValueIndex],
    ) -> Option<crate::model::plot_list::MinMax> {
        let slot = self.series_slot(id)?;
        let series = &mut self.series[slot];
        series
            .plot
            .min_max_on_range_cached(series.values.view(), start, end, plots)
    }

    /// Mark a series whose time-only rows still count as data rows for [`base_index`] (custom
    /// series, Phase C-c). Set at series creation / kind conversion by the engine, which owns
    /// the kind knowledge; an unknown id is ignored.
    pub fn set_rows_count_as_data(&mut self, id: SeriesId, flag: bool) {
        if let Some(s) = self
            .series_slot(id)
            .and_then(|slot| self.series.get_mut(slot))
        {
            s.rows_count_as_data = flag;
        }
    }

    /// Every bar time of a series, including bars past the replay cutoff.
    pub fn series_all_times(&self, id: SeriesId) -> Option<&[i64]> {
        self.series_times_by_slot(self.series_slot(id)?)
    }

    /// Raw series columns for platform-independent derived-data producers.
    pub fn series_data(&self, id: SeriesId) -> Option<(&[i64], [&[f64]; 4])> {
        let slot = self.series_slot(id)?;
        let s = self.series.get(slot)?;
        let times = self.series_times_by_slot(slot)?;
        let len = self.visible_len(times).min(s.values.len());
        let columns = s.values.columns();
        Some((
            &times[..len],
            [
                &columns[0][..len],
                &columns[1][..len],
                &columns[2][..len],
                &columns[3][..len],
            ],
        ))
    }

    fn series_times_by_slot(&self, mut slot: usize) -> Option<&[i64]> {
        let mut offset = 0usize;
        let mut len = self.series.get(slot)?.values.len();
        for _ in 0..self.series.len().max(1) {
            let series = self.series.get(slot)?;
            let Some(alias) = series.time_alias else {
                let end = offset.saturating_add(len).min(series.times.len());
                return series.times.get(offset.min(end)..end);
            };
            offset = offset.checked_add(alias.offset)?;
            len = len.min(alias.len);
            slot = self.series_slot(alias.source)?;
        }
        debug_assert!(false, "series time alias cycle");
        None
    }

    pub fn series_generation(&self, id: SeriesId) -> Option<u64> {
        Some(self.series.get(self.series_slot(id)?)?.generation)
    }

    #[doc(hidden)]
    pub fn last_lod_update_nodes(&self, id: SeriesId) -> Option<usize> {
        Some(
            self.series
                .get(self.series_slot(id)?)?
                .last_lod_update_nodes,
        )
    }

    /// Merged index of the last point that has data (the time-scale base index), or None.
    /// Whitespace rows (reference `{time}`-only items) occupy time points but carry no data, so —
    /// like the reference's `_getBaseIndex` (data-layer.ts:495-510), which reads the whitespace-filtered
    /// series rows — the base index is the last point holding a real bar in any series. When
    /// every series' rows are whitespace the index is 0 (the reference's initialized `baseIndex`).
    pub fn base_index(&self) -> Option<TimePointIndex> {
        if self.merged_times.is_empty() {
            return None;
        }
        let mut last_data_time: Option<i64> = None;
        for &slot in self.live_slots.values() {
            let s = &self.series[slot];
            let Some(times) = self.series_times_by_slot(slot) else {
                continue;
            };
            let row = s.values.len().min(times.len());
            for row in (0..row).rev() {
                let values = s.values.row(row);
                if s.rows_count_as_data || !is_whitespace_values(values) {
                    last_data_time = Some(match last_data_time {
                        Some(t) => t.max(times[row]),
                        None => times[row],
                    });
                    break;
                }
            }
        }
        match last_data_time {
            // The time came from a series, so it is in the merged union by construction; fall
            // back to the insertion point instead of panicking if that invariant ever breaks.
            Some(t) => Some(
                self.merged_times
                    .binary_search(&t)
                    .unwrap_or_else(|pos| pos.min(self.merged_times.len() - 1))
                    as TimePointIndex,
            ),
            None => Some(0),
        }
    }

    /// Full (re)assignment of a series' data. `times` must be ascending. Rebuilds the merged
    /// time points and re-maps every series onto the new index space. Resets the series'
    /// per-point colors (the host re-installs them against the new rows afterwards).
    pub fn set_data(
        &mut self,
        id: SeriesId,
        times: Vec<i64>,
        open: Vec<f64>,
        high: Vec<f64>,
        low: Vec<f64>,
        close: Vec<f64>,
    ) -> bool {
        debug_assert!(
            times.windows(2).all(|w| w[0] < w[1]),
            "series times must be ascending unique"
        );
        let Some(slot) = self.series_slot(id) else {
            return false;
        };
        let s = &mut self.series[slot];
        s.times = times;
        s.time_alias = None;
        s.values = SeriesValues::Ohlc([open, high, low, close]);
        s.rebuild_lod();
        s.point_colors = [vec![], vec![], vec![]];
        s.generation = s.generation.wrapping_add(1);
        self.rebuild_merged();
        self.reindex_all();
        true
    }

    /// Full assignment for a scalar series. The one value column is canonical and exposed
    /// through all four reference-compatible plot slots without four stored copies.
    pub fn set_single_data(&mut self, id: SeriesId, times: Vec<i64>, values: Vec<f64>) -> bool {
        debug_assert_eq!(times.len(), values.len());
        debug_assert!(times.windows(2).all(|window| window[0] < window[1]));
        let Some(slot) = self.series_slot(id) else {
            return false;
        };
        let series = &mut self.series[slot];
        series.times = times;
        series.time_alias = None;
        series.values = SeriesValues::Single(values);
        series.rebuild_lod();
        series.point_colors = [vec![], vec![], vec![]];
        series.generation = series.generation.wrapping_add(1);
        self.rebuild_merged();
        self.reindex_all();
        true
    }

    /// Install a scalar series whose timestamps are a contiguous suffix/range of another live
    /// series. Only the source identity and row range are retained; values remain canonically
    /// owned by this series and no timestamp/index columns are duplicated.
    pub fn set_single_data_aligned(
        &mut self,
        id: SeriesId,
        source: SeriesId,
        source_from: usize,
        values: Vec<f64>,
    ) -> bool {
        let Some(target_slot) = self.series_slot(id) else {
            return false;
        };
        let Some(source_slot) = self.series_slot(source) else {
            return false;
        };
        if target_slot == source_slot {
            return false;
        }
        let Some(source_times) = self.series_times_by_slot(source_slot) else {
            return false;
        };
        let source_len = self.visible_len(source_times);
        if source_from + values.len() != source_len {
            return false;
        }
        {
            let target = &mut self.series[target_slot];
            target.times = Vec::new();
            target.time_alias = Some(TimeAlias {
                source,
                offset: source_from,
                len: values.len(),
            });
            target.values = SeriesValues::Single(values);
            target.rebuild_lod();
            target.point_colors = [vec![], vec![], vec![]];
            target.generation = target.generation.wrapping_add(1);
        }
        self.copy_plot_range(
            target_slot,
            source_slot,
            source_from,
            source_len - source_from,
        );
        true
    }

    /// Replace an aligned scalar output suffix after an incremental source repair. The unchanged
    /// prefix and its colors stay in place; current replacement and append remain tail-local.
    pub fn update_single_aligned(
        &mut self,
        id: SeriesId,
        source: SeriesId,
        source_from: usize,
        values: &[f64],
    ) -> Option<usize> {
        let target_slot = self.series_slot(id)?;
        let source_slot = self.series_slot(source)?;
        let alias = self.series[target_slot].time_alias?;
        if alias.source != source {
            return None;
        }
        // Before an indicator reaches warm-up it has no output rows. Keep that empty alias at the
        // current source suffix so successive appends do not manufacture a gap in the output.
        let alias_offset = if self.series[target_slot].values.len() == 0 && values.is_empty() {
            source_from
        } else {
            alias.offset
        };
        if source_from < alias_offset {
            return None;
        }
        let source_len = self.visible_len(self.series_times_by_slot(source_slot)?);
        if source_from + values.len() != source_len {
            return None;
        }
        let output_row = source_from - alias_offset;
        let source_plot_len = self.series[source_slot].plot.size();
        let plot_offset = alias_offset.min(source_plot_len);
        let output_len = source_len
            .saturating_sub(alias_offset)
            .min(source_plot_len - plot_offset);
        let changed_from = output_row.min(output_len);
        if output_row > self.series[target_slot].values.len() {
            return None;
        }
        {
            let target = &mut self.series[target_slot];
            let mut column =
                match std::mem::replace(&mut target.values, SeriesValues::Single(Vec::new())) {
                    SeriesValues::Single(values) => values,
                    SeriesValues::Ohlc(mut columns) => std::mem::take(&mut columns[3]),
                };
            column.truncate(output_row);
            column.extend_from_slice(values);
            column.truncate(output_len);
            target.values = SeriesValues::Single(column);
            target.time_alias = Some(TimeAlias {
                source,
                offset: alias_offset,
                len: output_len,
            });
            for colors in &mut target.point_colors {
                if !colors.is_empty() {
                    colors.truncate(output_row);
                    colors.resize(output_len, POINT_COLOR_ABSENT);
                }
            }
            target.generation = target.generation.wrapping_add(1);
            target.rebuild_lod_range(changed_from..output_len);
        }
        self.copy_plot_range(target_slot, source_slot, plot_offset, output_len);
        Some(changed_from)
    }

    fn copy_plot_range(
        &mut self,
        target_slot: usize,
        source_slot: usize,
        offset: usize,
        len: usize,
    ) {
        debug_assert_ne!(target_slot, source_slot);
        if target_slot < source_slot {
            let (left, right) = self.series.split_at_mut(source_slot);
            left[target_slot]
                .plot
                .copy_range_from(&right[0].plot, offset, len);
        } else {
            let (left, right) = self.series.split_at_mut(target_slot);
            right[0]
                .plot
                .copy_range_from(&left[source_slot].plot, offset, len);
        }
    }

    /// Install the series' per-row color channels (reference data-item colors). Each channel is
    /// `None`/empty for absent, or must match the series' row count exactly; a length mismatch
    /// rejects the whole call (false, no partial state). Within a channel, a `0` entry means
    /// "no override at this row" ([`POINT_COLOR_ABSENT`]).
    pub fn set_point_colors(
        &mut self,
        id: SeriesId,
        channels: [Option<Vec<u32>>; POINT_COLOR_CHANNELS],
    ) -> bool {
        let Some(slot) = self.series_slot(id) else {
            return false;
        };
        let rows = self.series[slot].values.len();
        if channels
            .iter()
            .flatten()
            .any(|channel| !channel.is_empty() && channel.len() != rows)
        {
            return false;
        }
        let s = &mut self.series[slot];
        for (slot, channel) in s.point_colors.iter_mut().zip(channels) {
            *slot = channel.unwrap_or_default();
        }
        true
    }

    /// Set one installed row's color override, creating the aligned channel lazily.
    pub fn set_point_color(
        &mut self,
        id: SeriesId,
        channel: PointColorChannel,
        row: usize,
        color: u32,
    ) -> bool {
        let Some(slot) = self.series_slot(id) else {
            return false;
        };
        let rows = self.series[slot].values.len();
        if row >= rows {
            return false;
        }
        let colors = &mut self.series[slot].point_colors[channel as usize];
        if colors.is_empty() {
            colors.resize(rows, POINT_COLOR_ABSENT);
        }
        colors[row] = color;
        true
    }

    /// The per-point color override at `row` for `channel`, or `None` when the channel is
    /// absent or the row carries [`POINT_COLOR_ABSENT`]. Plot rows mirror raw rows, so a plot
    /// row offset indexes here directly.
    pub fn point_color(&self, id: SeriesId, channel: PointColorChannel, row: usize) -> Option<u32> {
        self.point_colors(id)?.color(channel, row)
    }

    /// Resolve every point-color channel once for a row-processing hot path.
    pub fn point_colors(&self, id: SeriesId) -> Option<PointColors<'_>> {
        let s = self.series.get(self.series_slot(id)?)?;
        Some(PointColors {
            channels: [&s.point_colors[0], &s.point_colors[1], &s.point_colors[2]],
        })
    }

    /// Whether the series has any per-point color channel installed.
    pub fn has_point_colors(&self, id: SeriesId) -> bool {
        self.series_slot(id)
            .and_then(|slot| self.series.get(slot))
            .is_some_and(|s| s.point_colors.iter().any(|c| !c.is_empty()))
    }

    /// Streaming update of a series' last point: replaces the last bar or appends a new one.
    /// The fast path (append at a new global max time, or replace an existing point) avoids a
    /// full rebuild.
    pub fn update(&mut self, id: SeriesId, time: i64, values: [f64; 4]) -> bool {
        self.update_styled_impl(id, time, values, [None; POINT_COLOR_CHANNELS], true)
    }

    /// [`update`] plus the target bar's per-point colors (reference `series.update` with data-item
    /// colors; `None` = no custom color for that channel). The color channels stay aligned
    /// with the rows in every path: appended rows push, a replaced last bar takes the new
    /// channels (a plain `update` clears that bar's overrides, matching the reference's whole-bar
    /// replacement), and a mid-history insert splices.
    pub fn update_styled(
        &mut self,
        id: SeriesId,
        time: i64,
        values: [f64; 4],
        colors: [Option<u32>; POINT_COLOR_CHANNELS],
    ) -> bool {
        self.update_styled_impl(id, time, values, colors, true)
    }

    fn update_styled_impl(
        &mut self,
        id: SeriesId,
        time: i64,
        values: [f64; 4],
        colors: [Option<u32>; POINT_COLOR_CHANNELS],
        update_lod: bool,
    ) -> bool {
        let Some(slot) = self.materialize_time_alias(id) else {
            return false;
        };
        if self.time_cutoff.is_some_and(|cutoff| time > cutoff) {
            let s = &mut self.series[slot];
            let row = lower_bound(&s.times, |&candidate| candidate < time);
            if s.times.get(row) == Some(&time) {
                s.values.set_row(row, values);
                for (channel, color) in s.point_colors.iter_mut().zip(colors) {
                    if !channel.is_empty() {
                        channel[row] = color.unwrap_or(POINT_COLOR_ABSENT);
                    }
                }
                if update_lod {
                    s.rebuild_lod_range(row..row + 1);
                }
            } else {
                s.times.insert(row, time);
                s.values.insert(row, values);
                for (channel, color) in s.point_colors.iter_mut().zip(colors) {
                    if !channel.is_empty() {
                        channel.insert(row, color.unwrap_or(POINT_COLOR_ABSENT));
                    }
                }
                if update_lod {
                    s.rebuild_lod();
                }
            }
            s.generation = s.generation.wrapping_add(1);
            return true;
        }
        let last_merged = self.merged_times.last().copied();

        // Case 1: brand-new global max time — appended at the end, no indices shift.
        if last_merged.is_none_or(|last| time > last) {
            let new_index = self.merged_times.len() as TimePointIndex;
            self.merged_times.push(time);
            self.time_points_generation = self.time_points_generation.wrapping_add(1);
            let s = &mut self.series[slot];
            let affected = s.values.len();
            push_raw(s, time, values, colors);
            if update_lod {
                s.rebuild_lod_range(affected..affected + 1);
            }
            s.plot.upsert_last(new_index);
            s.generation = s.generation.wrapping_add(1);
            return true;
        }

        // Case 2: an existing merged time, at or after this series' own last point — a
        // replace-last or append-at-series-end that maps to a non-decreasing plot index.
        let series_last = self.series[slot].times.last().copied();
        let existing = self.merged_times.binary_search(&time).ok();
        if let (Some(pos), true) = (existing, series_last.is_none_or(|lt| time >= lt)) {
            let s = &mut self.series[slot];
            let affected = if series_last == Some(time) {
                let row = s.times.len() - 1;
                s.values.set_row(row, values);
                for (channel, color) in s.point_colors.iter_mut().zip(colors) {
                    if !channel.is_empty() {
                        channel[row] = color.unwrap_or(POINT_COLOR_ABSENT);
                    }
                }
                row
            } else {
                let row = s.values.len();
                push_raw(s, time, values, colors);
                row
            };
            if update_lod {
                s.rebuild_lod_range(affected..affected + 1);
            }
            s.plot.upsert_last(pos as TimePointIndex);
            s.generation = s.generation.wrapping_add(1);
            return true;
        }

        // Case 3: insert into the middle of this series (and possibly the merged set) — rebuild.
        let s = &mut self.series[slot];
        let insert = lower_bound(&s.times, |&t| t < time);
        let inserted = s.times.get(insert) != Some(&time);
        if !inserted {
            s.values.set_row(insert, values);
            for (channel, color) in s.point_colors.iter_mut().zip(colors) {
                if !channel.is_empty() {
                    channel[insert] = color.unwrap_or(POINT_COLOR_ABSENT);
                }
            }
            if update_lod {
                s.rebuild_lod_range(insert..insert + 1);
            }
        } else {
            s.times.insert(insert, time);
            s.values.insert(insert, values);
            for (channel, color) in s.point_colors.iter_mut().zip(colors) {
                if !channel.is_empty() {
                    channel.insert(insert, color.unwrap_or(POINT_COLOR_ABSENT));
                }
            }
            if update_lod {
                s.rebuild_lod();
            }
        }
        s.generation = s.generation.wrapping_add(1);
        self.rebuild_merged();
        self.reindex_all();
        true
    }

    /// Apply an ascending, unique batch as one logical data-layer mutation. Tail-only input keeps
    /// the existing O(1)-per-row append/replace path; a historical batch is merged in O(n + k)
    /// and rebuilds the shared index once instead of once per row. Returns the first affected row
    /// in the resulting source series.
    pub fn update_many(
        &mut self,
        id: SeriesId,
        times: &[i64],
        values: [&[f64]; 4],
    ) -> Option<usize> {
        if self
            .series_slot(id)
            .is_some_and(|slot| matches!(self.series[slot].values, SeriesValues::Single(_)))
            && values[0] == values[1]
            && values[0] == values[2]
            && values[0] == values[3]
        {
            return self.update_many_single(id, times, values[0]);
        }
        let slot = self.materialize_time_alias(id)?;
        if times.is_empty() {
            return Some(self.series[slot].times.len());
        }
        debug_assert!(times.windows(2).all(|window| window[0] < window[1]));
        debug_assert!(values.iter().all(|column| column.len() == times.len()));

        let affected = lower_bound(&self.series[slot].times, |&time| time < times[0]);
        if self.series[slot]
            .times
            .last()
            .is_none_or(|&last| times[0] >= last)
        {
            for row in 0..times.len() {
                self.update_styled_impl(
                    id,
                    times[row],
                    [
                        values[0][row],
                        values[1][row],
                        values[2][row],
                        values[3][row],
                    ],
                    [None; POINT_COLOR_CHANNELS],
                    false,
                );
            }
            let series = &mut self.series[slot];
            series.rebuild_lod_range(affected..series.values.len());
            return Some(affected);
        }

        let new_time_points = times
            .iter()
            .filter(|time| self.merged_times.binary_search(time).is_err())
            .count();
        let old = &self.series[slot];
        let timeline_shift = times
            .iter()
            .any(|time| old.times.binary_search(time).is_err());
        let old_values = old.values.columns();
        let capacity = old.times.len() + times.len();
        let mut merged_times = Vec::with_capacity(capacity);
        let mut merged_values: [Vec<f64>; 4] =
            std::array::from_fn(|_| Vec::with_capacity(capacity));
        let mut merged_colors: [Vec<u32>; POINT_COLOR_CHANNELS] = std::array::from_fn(|channel| {
            if old.point_colors[channel].is_empty() {
                Vec::new()
            } else {
                Vec::with_capacity(capacity)
            }
        });
        let mut old_row = 0usize;
        let mut new_row = 0usize;
        while old_row < old.times.len() || new_row < times.len() {
            let take_new = old_row == old.times.len()
                || (new_row < times.len() && times[new_row] <= old.times[old_row]);
            if take_new {
                let replaces = old_row < old.times.len() && times[new_row] == old.times[old_row];
                merged_times.push(times[new_row]);
                for (column, source) in merged_values.iter_mut().zip(values) {
                    column.push(source[new_row]);
                }
                for colors in &mut merged_colors {
                    if !colors.is_empty() || colors.capacity() > 0 {
                        colors.push(POINT_COLOR_ABSENT);
                    }
                }
                new_row += 1;
                old_row += usize::from(replaces);
            } else {
                merged_times.push(old.times[old_row]);
                for (column, source) in merged_values.iter_mut().zip(old_values) {
                    column.push(source[old_row]);
                }
                for (column, source) in merged_colors.iter_mut().zip(&old.point_colors) {
                    if !source.is_empty() {
                        column.push(source[old_row]);
                    }
                }
                old_row += 1;
            }
        }

        let series = &mut self.series[slot];
        series.times = merged_times;
        series.values = SeriesValues::Ohlc(merged_values);
        if timeline_shift {
            series.rebuild_lod();
        } else {
            let end = series
                .times
                .binary_search(times.last().expect("non-empty batch"))
                .expect("replacement time remains installed")
                + 1;
            series.rebuild_lod_range(affected..end);
        }
        series.point_colors = merged_colors;
        series.generation = series.generation.wrapping_add(times.len() as u64);
        self.rebuild_merged();
        self.time_points_generation = self
            .time_points_generation
            .wrapping_add(new_time_points.saturating_sub(1) as u64);
        self.reindex_all();
        Some(affected)
    }

    /// Scalar-series variant of [`Self::update_many`]. It preserves one canonical value column
    /// through historical merges instead of constructing four identical temporary columns.
    pub fn update_many_single(
        &mut self,
        id: SeriesId,
        times: &[i64],
        values: &[f64],
    ) -> Option<usize> {
        let slot = self.materialize_time_alias(id)?;
        if times.is_empty() {
            return Some(self.series[slot].times.len());
        }
        debug_assert_eq!(times.len(), values.len());
        debug_assert!(times.windows(2).all(|window| window[0] < window[1]));

        let affected = lower_bound(&self.series[slot].times, |&time| time < times[0]);
        if self.series[slot]
            .times
            .last()
            .is_none_or(|&last| times[0] >= last)
        {
            for (&time, &value) in times.iter().zip(values) {
                self.update_styled_impl(id, time, [value; 4], [None; POINT_COLOR_CHANNELS], false);
            }
            let series = &mut self.series[slot];
            series.rebuild_lod_range(affected..series.values.len());
            return Some(affected);
        }

        let new_time_points = times
            .iter()
            .filter(|time| self.merged_times.binary_search(time).is_err())
            .count();
        let old = &self.series[slot];
        let timeline_shift = times
            .iter()
            .any(|time| old.times.binary_search(time).is_err());
        let old_values = old.values.columns()[3];
        let capacity = old.times.len() + times.len();
        let mut merged_times = Vec::with_capacity(capacity);
        let mut merged_values = Vec::with_capacity(capacity);
        let mut merged_colors: [Vec<u32>; POINT_COLOR_CHANNELS] = std::array::from_fn(|channel| {
            if old.point_colors[channel].is_empty() {
                Vec::new()
            } else {
                Vec::with_capacity(capacity)
            }
        });
        let mut old_row = 0usize;
        let mut new_row = 0usize;
        while old_row < old.times.len() || new_row < times.len() {
            let take_new = old_row == old.times.len()
                || (new_row < times.len() && times[new_row] <= old.times[old_row]);
            if take_new {
                let replaces = old_row < old.times.len() && times[new_row] == old.times[old_row];
                merged_times.push(times[new_row]);
                merged_values.push(values[new_row]);
                for colors in &mut merged_colors {
                    if !colors.is_empty() || colors.capacity() > 0 {
                        colors.push(POINT_COLOR_ABSENT);
                    }
                }
                new_row += 1;
                old_row += usize::from(replaces);
            } else {
                merged_times.push(old.times[old_row]);
                merged_values.push(old_values[old_row]);
                for (column, source) in merged_colors.iter_mut().zip(&old.point_colors) {
                    if !source.is_empty() {
                        column.push(source[old_row]);
                    }
                }
                old_row += 1;
            }
        }

        let series = &mut self.series[slot];
        series.times = merged_times;
        series.values = SeriesValues::Single(merged_values);
        if timeline_shift {
            series.rebuild_lod();
        } else {
            let end = series
                .times
                .binary_search(times.last().expect("non-empty batch"))
                .expect("replacement time remains installed")
                + 1;
            series.rebuild_lod_range(affected..end);
        }
        series.point_colors = merged_colors;
        series.generation = series.generation.wrapping_add(times.len() as u64);
        self.rebuild_merged();
        self.time_points_generation = self
            .time_points_generation
            .wrapping_add(new_time_points.saturating_sub(1) as u64);
        self.reindex_all();
        Some(affected)
    }

    /// Remove the last `count` rows of a series (reference `popSeriesData`, data-layer.ts:338-383):
    /// `count` 0 is a no-op, larger counts clamp to the row count. Per-point color channels
    /// truncate in lockstep with their rows, and the merged time points are rebuilt so times
    /// no series occupies anymore leave the shared axis. Returns the new row count.
    pub fn pop(&mut self, id: SeriesId, count: usize) -> Option<usize> {
        let slot = self.materialize_time_alias(id)?;
        let keep = self.series[slot].times.len().saturating_sub(count);
        let s = &mut self.series[slot];
        if keep == s.times.len() {
            return Some(keep);
        }
        s.times.truncate(keep);
        s.values.truncate(keep);
        s.rebuild_lod();
        for channel in &mut s.point_colors {
            if !channel.is_empty() {
                channel.truncate(keep);
            }
        }
        s.generation = s.generation.wrapping_add(1);
        self.rebuild_merged();
        self.reindex_all();
        Some(keep)
    }

    /// Drop the newest rows of a series so at most `keep` remain, with [`Self::pop`] semantics.
    /// When the dropped times are exactly the tail of the merged axis and no other owned timeline
    /// reaches them, the merged axis, this series' plot indices, and its LOD shrink in place in
    /// `O(dropped + series)`; any other shape (shared tail times, a replay cutoff) falls back to
    /// the `O(total rows)` [`Self::pop`] rebuild. Returns the new row count.
    pub fn truncate_tail(&mut self, id: SeriesId, keep: usize) -> Option<usize> {
        let slot = self.materialize_time_alias(id)?;
        let len = self.series[slot].times.len();
        if keep >= len {
            return Some(len);
        }
        let dropped = len - keep;
        let first_dropped = self.series[slot].times[keep];
        let merged_keep = self
            .merged_times
            .len()
            .checked_sub(dropped)
            .filter(|&merged_keep| {
                self.time_cutoff.is_none()
                    && self.merged_times[merged_keep..] == self.series[slot].times[keep..]
            });
        let exclusive_tail = self.live_slots.values().all(|&other| {
            other == slot
                || self.series[other].time_alias.is_some()
                || self.series[other]
                    .times
                    .last()
                    .is_none_or(|&last| last < first_dropped)
        });
        let Some(merged_keep) = merged_keep.filter(|_| exclusive_tail) else {
            return self.pop(id, dropped);
        };
        let s = &mut self.series[slot];
        s.times.truncate(keep);
        s.values.truncate(keep);
        for channel in &mut s.point_colors {
            if !channel.is_empty() {
                channel.truncate(keep);
            }
        }
        s.rebuild_lod_range(keep.saturating_sub(1)..keep);
        s.plot.truncate(keep);
        s.generation = s.generation.wrapping_add(1);
        // Removing only the trailing union times leaves every surviving logical index in place,
        // so no merged-time rebase mapping is needed.
        self.merged_times.truncate(merged_keep);
        self.time_points_generation = self.time_points_generation.wrapping_add(1);
        let aliases = self
            .live_slots
            .values()
            .filter_map(|&alias| {
                self.resolved_alias_range(alias)
                    .filter(|&(source_slot, _, _)| source_slot == slot)
                    .map(|range| (alias, range))
            })
            .collect::<Vec<_>>();
        for (alias, (source_slot, offset, len)) in aliases {
            self.copy_plot_range(alias, source_slot, offset, len);
        }
        Some(keep)
    }

    /// Drop the **oldest** rows of a series until at most `keep` remain (the eviction half of the
    /// `max_points` retention policy; [`pop`] is its newest-first counterpart). Per-point color
    /// channels shift in lockstep with their rows, and the merged time points are rebuilt so times
    /// no series occupies anymore leave the shared axis. Returns the new row count.
    ///
    /// Cost is `O(total rows)` — the row shift plus a merged rebuild and reindex — so callers must
    /// not run this once per appended point. The engine trims with hysteresis for exactly that
    /// reason (see `ChartEngine::enforce_series_cap`).
    pub fn trim_front(&mut self, id: SeriesId, keep: usize) -> Option<usize> {
        let slot = self.materialize_time_alias(id)?;
        let len = self.series[slot].times.len();
        if len <= keep {
            return Some(len);
        }
        let drop = len - keep;
        let s = &mut self.series[slot];
        s.times.drain(..drop);
        s.values.drain_front(drop);
        s.rebuild_lod();
        for channel in &mut s.point_colors {
            if !channel.is_empty() {
                channel.drain(..drop);
            }
        }
        s.generation = s.generation.wrapping_add(1);
        self.rebuild_merged();
        self.reindex_all();
        Some(keep)
    }

    fn rebuild_merged(&mut self) {
        let total: usize = self
            .live_slots
            .values()
            .filter(|&&slot| self.series[slot].time_alias.is_none())
            .map(|&slot| self.series[slot].times.len())
            .sum();
        let all = &mut self.merged_times_scratch;
        all.clear();
        if all.capacity() < total {
            all.reserve(total);
        }
        for &slot in self.live_slots.values() {
            if self.series[slot].time_alias.is_none() {
                let times = &self.series[slot].times;
                let len = self.time_cutoff.map_or(times.len(), |cutoff| {
                    times.partition_point(|&time| time <= cutoff)
                });
                all.extend_from_slice(&times[..len]);
            }
        }
        all.sort_unstable();
        all.dedup();
        if *all != self.merged_times {
            if self.capture_merged_time_rebase && self.merged_time_rebase_source.is_none() {
                self.merged_time_rebase_source = Some(self.merged_times.clone());
            }
            std::mem::swap(&mut self.merged_times, all);
            self.time_points_generation = self.time_points_generation.wrapping_add(1);
        }
    }

    fn reindex_all(&mut self) {
        // Reindex owned timelines first. Aliased outputs copy a range from their ultimate owned
        // source, so they retain no mapping allocation when that source is dense.
        let merged = &self.merged_times;
        for &slot in self.live_slots.values() {
            if self.series[slot].time_alias.is_none() {
                let s = &mut self.series[slot];
                let len = self.time_cutoff.map_or(s.times.len(), |cutoff| {
                    s.times.partition_point(|&time| time <= cutoff)
                });
                s.plot.rebuild_from(merged, &s.times[..len]);
            }
        }
        let aliases = self
            .live_slots
            .values()
            .filter_map(|&slot| self.resolved_alias_range(slot).map(|range| (slot, range)))
            .collect::<Vec<_>>();
        for (slot, (source_slot, offset, len)) in aliases {
            self.copy_plot_range(slot, source_slot, offset, len);
        }
    }

    fn resolved_alias_range(&self, mut slot: usize) -> Option<(usize, usize, usize)> {
        let mut offset = 0usize;
        let len = self.series.get(slot)?.values.len();
        let mut aliased = false;
        for _ in 0..self.series.len().max(1) {
            let Some(alias) = self.series.get(slot)?.time_alias else {
                let source_size = self.series[slot].plot.size();
                let offset = offset.min(source_size);
                let available = source_size - offset;
                return aliased.then_some((slot, offset, len.min(available)));
            };
            aliased = true;
            offset = offset.checked_add(alias.offset)?;
            slot = self.series_slot(alias.source)?;
        }
        debug_assert!(false, "series time alias cycle");
        None
    }
}

fn push_raw(
    s: &mut RawSeries,
    time: i64,
    values: [f64; 4],
    colors: [Option<u32>; POINT_COLOR_CHANNELS],
) {
    s.times.push(time);
    s.values.push(values);
    for (channel, color) in s.point_colors.iter_mut().zip(colors) {
        if !channel.is_empty() {
            channel.push(color.unwrap_or(POINT_COLOR_ABSENT));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::plot_list::{MismatchDirection, PlotValueIndex};

    /// Value of a series at a merged *index* (maps index -> sparse row).
    fn value_at_index(
        dl: &DataLayer,
        id: SeriesId,
        index: TimePointIndex,
        plot: PlotValueIndex,
    ) -> f64 {
        let row = dl
            .plot(id)
            .search(index, MismatchDirection::None)
            .expect("index present");
        dl.plot(id).value_at(row, plot)
    }

    /// Sets a single-value series (all OHLC = the value) at the given times.
    fn set(dl: &mut DataLayer, id: SeriesId, times: &[i64], vals: &[f64]) {
        let col = |f: fn(f64) -> f64| vals.iter().map(|&v| f(v)).collect::<Vec<f64>>();
        dl.set_data(
            id,
            times.to_vec(),
            col(|v| v),
            col(|v| v),
            col(|v| v),
            col(|v| v),
        );
    }

    fn indices(dl: &DataLayer, id: SeriesId) -> Vec<TimePointIndex> {
        dl.plot(id).indices().collect()
    }

    #[test]
    fn replay_cutoff_masks_without_discarding_canonical_rows() {
        let mut dl = DataLayer::new();
        let first = dl.add_series();
        let second = dl.add_series();
        set(&mut dl, first, &[1, 2, 3, 4], &[10.0, 20.0, 30.0, 40.0]);
        set(&mut dl, second, &[2, 4, 6], &[2.0, 4.0, 6.0]);

        assert!(dl.set_time_cutoff(Some(3)));
        assert_eq!(dl.merged_times(), &[1, 2, 3]);
        assert_eq!(dl.series_data(first).unwrap().0, &[1, 2, 3]);
        assert_eq!(dl.series_data(second).unwrap().0, &[2]);
        // Replay stepping walks the full canonical timeline behind the cutoff.
        assert_eq!(dl.canonical_time_after(3), Some(4));
        assert_eq!(dl.canonical_time_after(4), Some(6));
        assert_eq!(dl.canonical_time_after(6), None);
        assert_eq!(dl.canonical_time_before(3), Some(2));
        assert_eq!(dl.canonical_time_before(1), None);
        assert_eq!(dl.canonical_time_bounds(), Some((1, 6)));
        assert_eq!(indices(&dl, first), vec![0, 1, 2]);
        assert_eq!(indices(&dl, second), vec![1]);

        assert!(dl.update(first, 5, [50.0; 4]));
        assert_eq!(dl.merged_times(), &[1, 2, 3]);
        assert_eq!(dl.series_data(first).unwrap().0, &[1, 2, 3]);

        assert!(dl.set_time_cutoff(Some(5)));
        assert_eq!(dl.merged_times(), &[1, 2, 3, 4, 5]);
        assert_eq!(dl.series_data(first).unwrap().0, &[1, 2, 3, 4, 5]);
        assert_eq!(
            dl.series_data(first).unwrap().1[3],
            &[10.0, 20.0, 30.0, 40.0, 50.0]
        );
        assert!(!dl.set_time_cutoff(Some(5)));
        assert!(dl.set_time_cutoff(None));
        assert_eq!(dl.merged_times(), &[1, 2, 3, 4, 5, 6]);
    }

    fn assert_lod_matches_fresh(dl: &DataLayer, id: SeriesId) {
        let slot = dl.series_slot(id).unwrap();
        let series = &dl.series[slot];
        let values = series.values.view();
        let mut fresh = LodPyramid::default();
        fresh.rebuild(values);
        let len = series.values.len();
        for range in [0..len, len / 7..len * 6 / 7, len.saturating_sub(97)..len] {
            let actual = series
                .lod
                .view(values)
                .rows_on_range(range.clone(), usize::MAX)
                .0
                .iter()
                .collect::<Vec<_>>();
            let expected = fresh
                .view(values)
                .rows_on_range(range, usize::MAX)
                .0
                .iter()
                .collect::<Vec<_>>();
            assert_eq!(actual, expected);
        }
        assert_eq!(series.lod.logical_bytes(), fresh.logical_bytes());
    }

    #[test]
    fn lod_tracks_batches_corrections_insertions_truncation_and_removal() {
        let mut dl = DataLayer::new();
        let id = dl.add_series();
        let rows = 1_024usize;
        let times = (0..rows).map(|row| row as i64 * 2).collect::<Vec<_>>();
        let close = (0..rows)
            .map(|row| 100.0 + (row as f64 * 0.07).sin())
            .collect::<Vec<_>>();
        let open = close.iter().map(|value| value - 0.1).collect();
        let high = close.iter().map(|value| value + 0.5).collect();
        let low = close.iter().map(|value| value - 0.5).collect();
        assert!(dl.set_data(id, times, open, high, low, close));
        assert_lod_matches_fresh(&dl, id);

        let last_time = (rows as i64 - 1) * 2;
        assert!(dl.update(id, last_time, [101.0, 200.0, -100.0, 102.0]));
        assert!(dl.last_lod_update_nodes(id).unwrap() <= 4);
        assert_lod_matches_fresh(&dl, id);

        assert!(dl.update(id, last_time + 2, [102.0, 103.0, 101.0, 102.5]));
        assert!(dl.last_lod_update_nodes(id).unwrap() <= 4);
        assert_lod_matches_fresh(&dl, id);

        let batch_times = (1..=100)
            .map(|row| last_time + 2 + row * 2)
            .collect::<Vec<_>>();
        let batch_close = (0..100)
            .map(|row| 103.0 + row as f64 * 0.01)
            .collect::<Vec<_>>();
        let batch_open = batch_close.clone();
        let batch_high = batch_close
            .iter()
            .map(|value| value + 0.2)
            .collect::<Vec<_>>();
        let batch_low = batch_close
            .iter()
            .map(|value| value - 0.2)
            .collect::<Vec<_>>();
        assert_eq!(
            dl.update_many(
                id,
                &batch_times,
                [&batch_open, &batch_high, &batch_low, &batch_close],
            ),
            Some(rows + 1)
        );
        assert!(dl.last_lod_update_nodes(id).unwrap() < batch_times.len());
        assert_lod_matches_fresh(&dl, id);

        assert!(dl.update(id, 400, [100.0, 500.0, -500.0, 101.0]));
        assert!(dl.last_lod_update_nodes(id).unwrap() <= 4);
        assert_lod_matches_fresh(&dl, id);

        assert!(dl.update(id, 401, [100.0, 101.0, 99.0, 100.5]));
        assert_lod_matches_fresh(&dl, id);

        assert_eq!(dl.pop(id, 37), Some(rows + 102 - 37));
        assert_lod_matches_fresh(&dl, id);
        assert_eq!(dl.trim_front(id, 500), Some(500));
        assert_lod_matches_fresh(&dl, id);

        let replacement_times = (0..300).map(|row| row as i64 * 3).collect::<Vec<_>>();
        let replacement = (0..300).map(|row| row as f64).collect::<Vec<_>>();
        assert!(dl.set_single_data(id, replacement_times, replacement));
        assert_lod_matches_fresh(&dl, id);
        assert!(dl.memory_usage().lod_bytes > 0);
        assert!(dl.remove_series(id));
        assert_eq!(dl.memory_usage().lod_bytes, 0);
    }

    #[test]
    fn memory_attribution_has_one_ohlc_owner_and_dense_indices() {
        let mut dl = DataLayer::new();
        let source = dl.add_series();
        dl.set_data(
            source,
            vec![1, 2, 3, 4],
            vec![10.0; 4],
            vec![11.0; 4],
            vec![9.0; 4],
            vec![10.5; 4],
        );

        let source_usage = dl.series_memory_usage(source).unwrap();
        assert_eq!(
            source_usage.owned_time_bytes,
            4 * std::mem::size_of::<i64>()
        );
        assert_eq!(
            source_usage.canonical_value_bytes,
            4 * 4 * std::mem::size_of::<f64>()
        );
        assert_eq!(source_usage.plot_index_bytes, 0);
        assert!(source_usage.dense_index_view);
        assert_eq!(
            dl.memory_usage().merged_time_bytes,
            4 * std::mem::size_of::<i64>()
        );
    }

    #[test]
    fn aligned_scalar_output_owns_only_values() {
        let mut dl = DataLayer::new();
        let source = dl.add_series();
        let output = dl.add_series();
        set(&mut dl, source, &[1, 2, 3, 4], &[10.0, 20.0, 30.0, 40.0]);
        assert!(dl.set_single_data_aligned(output, source, 1, vec![2.0, 3.0, 4.0]));

        let usage = dl.series_memory_usage(output).unwrap();
        assert_eq!(usage.rows, 3);
        assert_eq!(usage.owned_time_bytes, 0);
        assert_eq!(usage.canonical_value_bytes, 3 * std::mem::size_of::<f64>());
        assert_eq!(usage.plot_index_bytes, 0);
        assert!(usage.aligned_time_view);
        assert!(usage.dense_index_view);
        assert_eq!(dl.series_data(output).unwrap().0, &[2, 3, 4]);
    }

    #[test]
    fn independently_timed_series_retain_sparse_mapping() {
        let mut dl = DataLayer::new();
        let odd = dl.add_series();
        let even = dl.add_series();
        set(&mut dl, odd, &[1, 3, 5], &[1.0, 3.0, 5.0]);
        set(&mut dl, even, &[2, 4], &[2.0, 4.0]);

        let usage = dl.series_memory_usage(odd).unwrap();
        assert_eq!(
            usage.plot_index_bytes,
            3 * std::mem::size_of::<TimePointIndex>()
        );
        assert!(!usage.dense_index_view);
        assert_eq!(indices(&dl, odd), [0, 2, 4]);
        assert_eq!(indices(&dl, even), [1, 3]);
    }

    #[test]
    fn large_small_large_replacement_reuses_merge_high_water() {
        let mut dl = DataLayer::new();
        let source = dl.add_series();
        let install = |dl: &mut DataLayer, rows: usize| {
            let times = (0..rows).map(|row| row as i64).collect::<Vec<_>>();
            let values = (0..rows).map(|row| row as f64).collect::<Vec<_>>();
            dl.set_data(
                source,
                times,
                values.clone(),
                values.clone(),
                values.clone(),
                values,
            );
        };

        install(&mut dl, 10_000);
        let first = dl.memory_usage().allocated_capacity_bytes;
        install(&mut dl, 2);
        assert_eq!(
            dl.memory_usage().canonical_value_bytes,
            2 * 4 * std::mem::size_of::<f64>()
        );
        install(&mut dl, 10_000);
        let second = dl.memory_usage().allocated_capacity_bytes;

        assert!(second <= first + 64, "{first} -> {second}");
    }

    #[test]
    fn merged_union_and_per_series_indices() {
        let mut dl = DataLayer::new();
        let a = dl.add_series();
        let b = dl.add_series();
        // A at times 1,2,3 ; B at 2,4 -> merged 1,2,3,4
        set(&mut dl, a, &[1, 2, 3], &[10.0, 20.0, 30.0]);
        set(&mut dl, b, &[2, 4], &[5.0, 7.0]);

        assert_eq!(dl.merged_times(), &[1, 2, 3, 4]);
        assert_eq!(dl.base_index(), Some(3));

        // A occupies merged indices 0,1,2 ; B occupies 1,3 (whitespace at 0,2)
        assert_eq!(indices(&dl, a), [0, 1, 2]);
        assert_eq!(indices(&dl, b), [1, 3]);
        assert!(dl.plot(b).contains(1));
        assert!(!dl.plot(b).contains(0));
        assert!(!dl.plot(b).contains(2));
    }

    #[test]
    fn adding_a_series_reindexes_existing() {
        let mut dl = DataLayer::new();
        let a = dl.add_series();
        set(&mut dl, a, &[10, 20, 30], &[1.0, 2.0, 3.0]);
        assert_eq!(indices(&dl, a), [0, 1, 2]);

        // new series introduces earlier + interleaved times -> A's indices shift
        let b = dl.add_series();
        set(&mut dl, b, &[5, 15, 25], &[9.0, 9.0, 9.0]);
        assert_eq!(dl.merged_times(), &[5, 10, 15, 20, 25, 30]);
        assert_eq!(indices(&dl, a), [1, 3, 5]);
        assert_eq!(indices(&dl, b), [0, 2, 4]);
    }

    #[test]
    fn update_appends_new_max_without_rebuild() {
        let mut dl = DataLayer::new();
        let a = dl.add_series();
        set(&mut dl, a, &[1, 2, 3], &[10.0, 20.0, 30.0]);
        dl.update(a, 4, [40.0, 41.0, 39.0, 40.0]);
        assert_eq!(dl.merged_times(), &[1, 2, 3, 4]);
        assert_eq!(indices(&dl, a), [0, 1, 2, 3]);
        assert_eq!(value_at_index(&dl, a, 3, PlotValueIndex::Close), 40.0);
    }

    #[test]
    fn update_replaces_last_point() {
        let mut dl = DataLayer::new();
        let a = dl.add_series();
        set(&mut dl, a, &[1, 2, 3], &[10.0, 20.0, 30.0]);
        dl.update(a, 3, [33.0, 35.0, 31.0, 34.0]);
        assert_eq!(dl.merged_times(), &[1, 2, 3]); // no new point
        assert_eq!(value_at_index(&dl, a, 2, PlotValueIndex::High), 35.0);
    }

    #[test]
    fn time_generation_tracks_sequence_changes_not_value_updates() {
        let mut dl = DataLayer::new();
        let id = dl.add_series();
        set(&mut dl, id, &[0, 60, 120, 86_400], &[1.0; 4]);
        let initial = dl.time_points_generation();

        set(&mut dl, id, &[0, 3_600, 7_200, 86_400], &[2.0; 4]);
        assert_ne!(dl.time_points_generation(), initial);
        let interior = dl.time_points_generation();

        set(&mut dl, id, &[0, 3_600, 7_200, 86_400], &[3.0; 4]);
        assert_eq!(dl.time_points_generation(), interior);

        set(&mut dl, id, &[-60, 3_600, 7_200, 86_400], &[3.0; 4]);
        let first = dl.time_points_generation();
        assert_ne!(first, interior);

        set(&mut dl, id, &[-60, 3_600, 7_200, 172_800], &[3.0; 4]);
        let last = dl.time_points_generation();
        assert_ne!(last, first);

        dl.update(id, 259_200, [4.0; 4]);
        let appended = dl.time_points_generation();
        assert_ne!(appended, last);

        dl.update(id, 259_200, [5.0; 4]);
        assert_eq!(dl.time_points_generation(), appended);
    }

    #[test]
    fn merged_time_mapping_interpolates_common_timestamps_and_extrapolates_with_unit_slope() {
        let mut dl = DataLayer::new();
        let id = dl.add_series();
        set(&mut dl, id, &[10, 20, 30], &[1.0; 3]);

        dl.begin_merged_time_transaction();
        assert!(dl.update(id, 15, [2.0; 4]));
        let mapping = dl.take_merged_time_mapping().unwrap();

        assert_eq!(mapping.map_logical(0.0), 0.0);
        assert_eq!(mapping.map_logical(0.5), 1.0);
        assert_eq!(mapping.map_logical(1.0), 2.0);
        assert_eq!(mapping.map_logical(2.0), 3.0);
        assert_eq!(mapping.map_logical(-1.25), -1.25);
        assert_eq!(mapping.map_logical(3.5), 4.5);
    }

    #[test]
    fn merged_time_mapping_is_identity_without_common_timestamps() {
        let mut dl = DataLayer::new();
        let id = dl.add_series();
        set(&mut dl, id, &[10, 20, 30], &[1.0; 3]);

        dl.begin_merged_time_transaction();
        set(&mut dl, id, &[40, 50, 60], &[2.0; 3]);
        let mapping = dl.take_merged_time_mapping().unwrap();
        assert_eq!(mapping.map_logical(-1.5), -1.5);
        assert_eq!(mapping.map_logical(1.25), 1.25);
        assert_eq!(mapping.map_logical(4.0), 4.0);
    }

    #[test]
    fn merged_time_mapping_uses_the_transaction_final_union() {
        let mut dl = DataLayer::new();
        let primary = dl.add_series();
        let divergent = dl.add_series();
        set(&mut dl, primary, &[10, 20, 30, 40], &[1.0; 4]);
        set(&mut dl, divergent, &[20], &[2.0]);

        dl.begin_merged_time_transaction();
        set(&mut dl, primary, &[15, 30, 40], &[3.0; 3]);
        set(&mut dl, divergent, &[20, 35], &[4.0; 2]);
        let mapping = dl.take_merged_time_mapping().unwrap();

        assert_eq!(dl.merged_times(), &[15, 20, 30, 35, 40]);
        assert_eq!(mapping.map_logical(1.0), 1.0); // shared timestamp 20
        assert_eq!(mapping.map_logical(2.0), 2.0); // shared timestamp 30
        assert_eq!(mapping.map_logical(3.0), 4.0); // shared timestamp 40
        assert_eq!(mapping.map_logical(2.5), 3.0);
    }

    #[test]
    fn merged_time_mapping_retains_only_slope_change_breakpoints() {
        let old: Vec<i64> = (0..10_000).map(|index| i64::from(index) * 2).collect();
        let mut new = old.clone();
        new.insert(5_000, 9_999);

        let mapping = MergedTimeMapping::between(&old, &new);

        assert_eq!(mapping.common_indices.len(), 4);
        assert_eq!(mapping.map_logical(4_999.5), 5_000.0);
        assert_eq!(mapping.map_logical(9_999.0), 10_000.0);
    }

    #[test]
    fn replacements_and_tail_appends_do_not_create_a_mapping() {
        let mut dl = DataLayer::new();
        let id = dl.add_series();
        set(&mut dl, id, &[10, 20, 30], &[1.0; 3]);

        dl.begin_merged_time_transaction();
        assert!(dl.update(id, 30, [2.0; 4]));
        assert!(dl.take_merged_time_mapping().is_none());

        dl.begin_merged_time_transaction();
        assert!(dl.update(id, 40, [3.0; 4]));
        assert!(dl.take_merged_time_mapping().is_none());
    }

    #[test]
    fn batch_update_merges_history_once_and_keeps_distinct_times() {
        let mut dl = DataLayer::new();
        let id = dl.add_series();
        set(&mut dl, id, &[1, 3, 5], &[10.0, 30.0, 50.0]);
        let before = dl.series_generation(id).unwrap();

        let times = [2, 3, 4];
        let values = [20.0, 33.0, 40.0];
        assert_eq!(
            dl.update_many(id, &times, [&values, &values, &values, &values]),
            Some(1)
        );

        let (actual_times, columns) = dl.series_data(id).unwrap();
        assert_eq!(actual_times, &[1, 2, 3, 4, 5]);
        assert_eq!(columns[3], &[10.0, 20.0, 33.0, 40.0, 50.0]);
        assert_eq!(dl.merged_times(), actual_times);
        assert_eq!(dl.series_generation(id), Some(before + 3));
    }

    #[test]
    fn batch_tail_replace_and_append_match_single_updates() {
        let mut batch = DataLayer::new();
        let batch_id = batch.add_series();
        set(&mut batch, batch_id, &[1, 2], &[10.0, 20.0]);

        let mut singles = DataLayer::new();
        let singles_id = singles.add_series();
        set(&mut singles, singles_id, &[1, 2], &[10.0, 20.0]);

        let times = [2, 3, 4];
        let values = [22.0, 30.0, 40.0];
        batch.update_many(batch_id, &times, [&values, &values, &values, &values]);
        for (&time, &value) in times.iter().zip(&values) {
            singles.update(singles_id, time, [value; 4]);
        }

        assert_eq!(batch.merged_times(), singles.merged_times());
        assert_eq!(
            batch.series_data(batch_id).unwrap().0,
            singles.series_data(singles_id).unwrap().0
        );
        assert_eq!(
            batch.series_data(batch_id).unwrap().1,
            singles.series_data(singles_id).unwrap().1
        );
    }

    #[test]
    fn update_into_other_series_gap_uses_existing_index() {
        let mut dl = DataLayer::new();
        let a = dl.add_series();
        let b = dl.add_series();
        set(&mut dl, a, &[1, 2, 3, 4], &[1.0, 2.0, 3.0, 4.0]);
        set(&mut dl, b, &[1, 4], &[9.0, 9.0]); // whitespace at 2,3
        // B gets a point at time 3 (an existing merged time, index 2)
        dl.update(b, 3, [7.0, 7.0, 7.0, 7.0]);
        assert_eq!(dl.merged_times(), &[1, 2, 3, 4]);
        assert!(dl.plot(b).contains(2)); // time 3 -> merged index 2
        assert_eq!(value_at_index(&dl, b, 2, PlotValueIndex::Close), 7.0);
    }

    #[test]
    fn empty_layer() {
        let mut dl = DataLayer::new();
        let a = dl.add_series();
        assert_eq!(dl.merged_times(), &[] as &[i64]);
        assert_eq!(dl.base_index(), None);
        assert!(dl.plot(a).is_empty());
    }

    #[test]
    fn point_colors_validate_lengths_and_clear() {
        let mut dl = DataLayer::new();
        let a = dl.add_series();
        set(&mut dl, a, &[1, 2, 3], &[10.0, 20.0, 30.0]);
        assert!(!dl.has_point_colors(a));

        // A channel longer than the row count rejects the whole call (no partial state).
        assert!(!dl.set_point_colors(a, [Some(vec![7, 8]), None, None]));
        assert!(!dl.has_point_colors(a));

        assert!(dl.set_point_colors(a, [Some(vec![11, 0, 33]), Some(vec![1, 2, 3]), None]));
        assert!(dl.has_point_colors(a));
        assert_eq!(dl.point_color(a, PointColorChannel::Body, 0), Some(11));
        assert_eq!(dl.point_color(a, PointColorChannel::Body, 1), None); // 0 = absent
        assert_eq!(dl.point_color(a, PointColorChannel::Body, 2), Some(33));
        assert_eq!(dl.point_color(a, PointColorChannel::Wick, 1), Some(2));
        assert_eq!(dl.point_color(a, PointColorChannel::Border, 1), None);

        // None/empty channels clear.
        assert!(dl.set_point_colors(a, [None, Some(vec![]), None]));
        assert!(!dl.has_point_colors(a));
    }

    #[test]
    fn set_data_resets_point_colors() {
        let mut dl = DataLayer::new();
        let a = dl.add_series();
        set(&mut dl, a, &[1, 2], &[10.0, 20.0]);
        assert!(dl.set_point_colors(a, [Some(vec![5, 6]), None, None]));
        set(&mut dl, a, &[1, 2, 3], &[10.0, 20.0, 30.0]);
        assert!(!dl.has_point_colors(a));
        assert_eq!(dl.point_color(a, PointColorChannel::Body, 0), None);
    }

    #[test]
    fn update_keeps_point_colors_aligned() {
        let mut dl = DataLayer::new();
        let a = dl.add_series();
        set(&mut dl, a, &[1, 2, 3], &[10.0, 20.0, 30.0]);
        assert!(dl.set_point_colors(a, [Some(vec![11, 22, 33]), None, None]));

        // Append with a styled update: the new row carries its override.
        dl.update_styled(a, 4, [40.0, 41.0, 39.0, 40.0], [Some(44), None, None]);
        assert_eq!(dl.point_color(a, PointColorChannel::Body, 3), Some(44));

        // Append with a plain update: the new row has no override, the channel stays aligned.
        dl.update(a, 5, [50.0, 51.0, 49.0, 50.0]);
        assert_eq!(dl.point_color(a, PointColorChannel::Body, 4), None);
        assert_eq!(dl.point_color(a, PointColorChannel::Body, 3), Some(44));

        // Replace-last with a plain update clears that bar's override (reference whole-bar
        // replacement); a styled replace sets it.
        dl.update(a, 5, [55.0, 56.0, 54.0, 55.0]);
        assert_eq!(dl.point_color(a, PointColorChannel::Body, 4), None);
        dl.update_styled(a, 5, [55.0, 56.0, 54.0, 55.0], [Some(55), None, None]);
        assert_eq!(dl.point_color(a, PointColorChannel::Body, 4), Some(55));
    }

    #[test]
    fn pop_truncates_rows_colors_and_merged_times() {
        let mut dl = DataLayer::new();
        let a = dl.add_series();
        let b = dl.add_series();
        set(&mut dl, a, &[1, 2, 3, 4], &[10.0, 20.0, 30.0, 40.0]);
        set(&mut dl, b, &[3, 4], &[90.0, 95.0]);
        assert!(dl.set_point_colors(a, [Some(vec![11, 22, 33, 44]), None, None]));

        // Clamp to the row count; colors shift along with their rows (reference popSeriesData).
        assert_eq!(dl.pop(a, 10), Some(0));
        assert!(indices(&dl, a).is_empty());
        // A's times left the merged axis; B's remain.
        assert_eq!(dl.merged_times(), &[3, 4]);
        assert!(!dl.has_point_colors(a));

        set(&mut dl, a, &[1, 2, 3, 4], &[10.0, 20.0, 30.0, 40.0]);
        assert!(dl.set_point_colors(a, [Some(vec![11, 22, 33, 44]), None, None]));
        assert_eq!(dl.pop(a, 0), Some(4)); // count 0 is a no-op
        assert_eq!(dl.pop(a, 2), Some(2));
        assert_eq!(indices(&dl, a), [0, 1]);
        assert_eq!(dl.point_color(a, PointColorChannel::Body, 0), Some(11));
        assert_eq!(dl.point_color(a, PointColorChannel::Body, 1), Some(22));
        assert_eq!(dl.point_color(a, PointColorChannel::Body, 2), None);
        // shared times 3,4 survive through B
        assert_eq!(dl.merged_times(), &[1, 2, 3, 4]);
        assert_eq!(dl.pop(a, 5), Some(0));
        assert_eq!(dl.merged_times(), &[3, 4]);
    }

    #[test]
    fn truncate_tail_shrinks_an_exclusive_tail_in_place_and_matches_pop() {
        let mut fast = DataLayer::new();
        let mut slow = DataLayer::new();
        for dl in [&mut fast, &mut slow] {
            let id = dl.add_series();
            let times = (0..200).collect::<Vec<i64>>();
            let close = (0..200).map(|row| 100.0 + row as f64).collect::<Vec<_>>();
            assert!(dl.set_data(
                id,
                times,
                close.clone(),
                close.iter().map(|value| value + 1.0).collect(),
                close.iter().map(|value| value - 1.0).collect(),
                close,
            ));
        }
        let generation = fast.time_points_generation();
        assert_eq!(fast.truncate_tail(0, 150), Some(150));
        assert_eq!(slow.pop(0, 50), Some(150));
        assert_ne!(fast.time_points_generation(), generation);
        assert_eq!(fast.merged_times(), slow.merged_times());
        assert_eq!(indices(&fast, 0), indices(&slow, 0));
        assert_eq!(fast.series_data(0), slow.series_data(0));
        assert_lod_matches_fresh(&fast, 0);
        assert!(fast.update(0, 150, [1.0, 2.0, 0.5, 1.5]));
        assert_eq!(indices(&fast, 0).len(), 151);
        assert_eq!(fast.truncate_tail(0, 151), Some(151));
        assert_eq!(fast.truncate_tail(0, 0), Some(0));
        assert!(fast.merged_times().is_empty());
        assert!(indices(&fast, 0).is_empty());
    }

    #[test]
    fn truncate_tail_falls_back_when_another_timeline_shares_the_tail() {
        let mut dl = DataLayer::new();
        let a = dl.add_series();
        let b = dl.add_series();
        set(&mut dl, a, &[1, 2, 3, 4], &[10.0, 20.0, 30.0, 40.0]);
        set(&mut dl, b, &[3, 4], &[90.0, 95.0]);
        assert_eq!(dl.truncate_tail(a, 2), Some(2));
        assert_eq!(dl.merged_times(), &[1, 2, 3, 4]);
        assert_eq!(indices(&dl, a), [0, 1]);
        assert_eq!(indices(&dl, b), [2, 3]);
    }

    #[test]
    fn trim_front_evicts_oldest_rows_colors_and_merged_times() {
        let mut dl = DataLayer::new();
        let a = dl.add_series();
        let b = dl.add_series();
        set(&mut dl, a, &[1, 2, 3, 4], &[10.0, 20.0, 30.0, 40.0]);
        set(&mut dl, b, &[3, 4], &[90.0, 95.0]);
        assert!(dl.set_point_colors(a, [Some(vec![11, 22, 33, 44]), None, None]));

        // Keeping at least the row count is a no-op.
        assert_eq!(dl.trim_front(a, 4), Some(4));
        assert_eq!(dl.trim_front(a, 9), Some(4));
        assert_eq!(dl.merged_times(), &[1, 2, 3, 4]);

        // Oldest-first: rows 1,2 leave; the surviving colors are those of rows 3,4.
        assert_eq!(dl.trim_front(a, 2), Some(2));
        assert_eq!(indices(&dl, a), [0, 1]);
        assert_eq!(dl.point_color(a, PointColorChannel::Body, 0), Some(33));
        assert_eq!(dl.point_color(a, PointColorChannel::Body, 1), Some(44));
        // Times 1,2 belonged to A alone, so they leave the shared axis; 3,4 survive through both.
        assert_eq!(dl.merged_times(), &[3, 4]);
        assert_eq!(dl.series_data(a).unwrap().1[3], &[30.0, 40.0]);
        // B is untouched by A's eviction.
        assert_eq!(dl.series_data(b).unwrap().0, &[3, 4]);

        assert_eq!(dl.trim_front(a, 0), Some(0));
        assert!(!dl.has_point_colors(a));
        assert_eq!(dl.merged_times(), &[3, 4]);
    }

    #[test]
    fn rows_count_as_data_series_anchor_the_base_index() {
        let mut dl = DataLayer::new();
        let a = dl.add_series();
        let nan = f64::NAN;
        // A custom series (Phase C-c): time-only (whitespace-style) rows whose values live
        // host-side. Like the reference's custom plot rows (which carry values), they count as data for
        // the base index once flagged.
        dl.set_data(
            a,
            vec![1, 2, 3],
            vec![nan, nan, nan],
            vec![nan, nan, nan],
            vec![nan, nan, nan],
            vec![nan, nan, nan],
        );
        // Unflagged, an all-whitespace series anchors on 0 (the reference's initialized baseIndex).
        assert_eq!(dl.base_index(), Some(0));
        dl.set_rows_count_as_data(a, true);
        assert_eq!(dl.base_index(), Some(2));
        // A second ordinary series' real bars still win by time, and clearing the flag
        // restores whitespace semantics.
        let b = dl.add_series();
        set(&mut dl, b, &[1], &[7.0]);
        assert_eq!(dl.base_index(), Some(2));
        dl.set_rows_count_as_data(a, false);
        assert_eq!(dl.base_index(), Some(0));
    }

    #[test]
    fn whitespace_rows_stay_in_place_and_off_the_base_index() {
        let mut dl = DataLayer::new();
        let a = dl.add_series();
        let nan = f64::NAN;
        // bars at 1,2,4 and explicit whitespace rows at 3,5 (reference `{time}`-only items)
        dl.set_data(
            a,
            vec![1, 2, 3, 4, 5],
            vec![10.0, 20.0, nan, 40.0, nan],
            vec![10.0, 20.0, nan, 40.0, nan],
            vec![10.0, 20.0, nan, 40.0, nan],
            vec![10.0, 20.0, nan, 40.0, nan],
        );
        // the whitespace times occupy merged slots (reference keeps the time-scale points)
        assert_eq!(dl.merged_times(), &[1, 2, 3, 4, 5]);
        assert_eq!(indices(&dl, a), [0, 1, 2, 3, 4]);
        assert!(dl.plot(a).is_whitespace_row(2));
        assert!(dl.plot(a).is_whitespace_row(4));
        // base index = the last point with real data (reference _getBaseIndex), not the trailing ws
        assert_eq!(dl.base_index(), Some(3));
    }

    #[test]
    fn whitespace_update_replaces_and_appends() {
        let mut dl = DataLayer::new();
        let a = dl.add_series();
        let nan = f64::NAN;
        set(&mut dl, a, &[1, 2, 3], &[10.0, 20.0, 30.0]);
        // reference `series.update` with a `{time}`-only item replaces the last bar with whitespace.
        dl.update(a, 3, [nan; 4]);
        assert!(dl.plot(a).is_whitespace_row(2));
        assert_eq!(dl.base_index(), Some(1));
        // a whitespace append creates a time point but does not move the base index
        dl.update(a, 4, [nan; 4]);
        assert_eq!(dl.merged_times(), &[1, 2, 3, 4]);
        assert_eq!(dl.base_index(), Some(1));
        // ...and a real bar at that whitespace time moves it again (the gated reference shift case)
        dl.update(a, 4, [40.0, 41.0, 39.0, 40.0]);
        assert!(!dl.plot(a).is_whitespace_row(3));
        assert_eq!(dl.base_index(), Some(3));
    }

    #[test]
    fn mid_history_insert_splices_point_colors() {
        let mut dl = DataLayer::new();
        let a = dl.add_series();
        set(&mut dl, a, &[1, 2, 4], &[10.0, 20.0, 40.0]);
        assert!(dl.set_point_colors(a, [Some(vec![11, 22, 44]), None, None]));

        // Insert a new bar at time 3 (mid-history rebuild): colors shift with the rows.
        dl.update_styled(a, 3, [30.0, 31.0, 29.0, 30.0], [Some(33), None, None]);
        assert_eq!(
            (0..4)
                .map(|row| dl.point_color(a, PointColorChannel::Body, row))
                .collect::<Vec<_>>(),
            vec![Some(11), Some(22), Some(33), Some(44)]
        );

        // Overwrite a mid-history bar with a plain update: only its override clears.
        dl.update(a, 2, [20.0, 21.0, 19.0, 20.0]);
        assert_eq!(dl.point_color(a, PointColorChannel::Body, 1), None);
        assert_eq!(dl.point_color(a, PointColorChannel::Body, 2), Some(33));
    }
}
