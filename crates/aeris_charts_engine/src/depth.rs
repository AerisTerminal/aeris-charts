//! Bounded, deterministic level-two order-book state.
//!
//! The book is the authoritative owner of sequence continuity, tick-grid normalization, current
//! levels, and time-bucketed historical snapshots. Hosts perform provider-specific decoding and
//! recovery; the engine reports a typed resync request instead of guessing across a gap.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use aeris_charts_render::draw_list::RasterImage;

pub const MAX_DEPTH_STREAMS: usize = 64;
pub const MAX_DEPTH_STREAM_KEY_BYTES: usize = 128;
pub const MAX_DEPTH_LEVELS_PER_SIDE: usize = 16_384;
pub const MAX_DEPTH_HISTORY_BUCKETS: usize = 8_192;
pub const MAX_DEPTH_HISTORY_CELLS: usize = 2_000_000;
pub const MAX_DEPTH_BATCH_UPDATES: usize = 1_000_000;
pub const MAX_DEPTH_EVENT_MARKERS: usize = 16_384;
pub const MAX_DEPTH_EVENT_LABEL_BYTES: usize = 256;
pub const MAX_DEPTH_REPLAY_UPDATES: usize = 1_000_000;
pub const MAX_DEPTH_HEATMAP_ROWS: usize = 4_096;
pub const MAX_DEPTH_HEATMAPS: usize = 16;
pub const MAX_DEPTH_EVENT_LAYERS: usize = 64;
pub const MAX_DEPTH_PROFILES: usize = 16;
pub const MAX_DEPTH_PROFILE_LEVELS_PER_SIDE: usize = 1_024;
pub const DEPTH_HEATMAP_CHUNK_COLUMNS: usize = 32;
const DEPTH_REPLAY_CHECKPOINT_INTERVAL: usize = 1_024;
const MAX_DEPTH_REPLAY_CHECKPOINTS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DepthSide {
    Bid,
    Ask,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum DepthEventKind {
    IcebergRefill,
    PulledLiquidity,
    SizeCluster,
    Sweep,
    Mixed,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DepthMicrostructureEvent {
    pub timestamp_micros: i64,
    pub price: f64,
    pub size: f64,
    pub side: Option<DepthSide>,
    pub kind: DepthEventKind,
    pub host_label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct DepthEventCluster {
    pub timestamp_micros: i64,
    pub price: f64,
    pub size: f64,
    pub side: Option<DepthSide>,
    pub kind: DepthEventKind,
    pub event_count: u32,
    pub host_label: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DepthLevel {
    pub price: f64,
    pub size: f64,
    pub order_count: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DepthSnapshot {
    pub timestamp_micros: i64,
    pub sequence: u64,
    pub bids: Vec<DepthLevel>,
    pub asks: Vec<DepthLevel>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DepthUpdate {
    pub timestamp_micros: i64,
    pub sequence: u64,
    pub previous_sequence: u64,
    pub side: DepthSide,
    pub level: DepthLevel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct DepthResyncRequest {
    pub expected_previous_sequence: u64,
    pub received_previous_sequence: u64,
    pub received_sequence: u64,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct DepthBucket {
    pub start_micros: i64,
    pub bids: Vec<DepthLevel>,
    pub asks: Vec<DepthLevel>,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct DepthLadderRow {
    pub price: f64,
    pub bid_size: Option<f64>,
    pub ask_size: Option<f64>,
    pub bid_order_count: Option<u32>,
    pub ask_order_count: Option<u32>,
    pub distance_from_touch_ticks: u32,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct DepthStudySnapshot {
    pub sequence: Option<u64>,
    pub best_bid: Option<DepthLevel>,
    pub best_ask: Option<DepthLevel>,
    pub bid_cumulative: Vec<DepthLevel>,
    pub ask_cumulative: Vec<DepthLevel>,
    pub imbalance: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DepthHeatmapOptions {
    pub pane_index: usize,
    pub price_min: f64,
    pub price_max: f64,
    pub minimum_size: f64,
    pub maximum_size: f64,
    pub bid_rgba: [u8; 4],
    pub ask_rgba: [u8; 4],
    pub opacity: f32,
}

impl Default for DepthHeatmapOptions {
    fn default() -> Self {
        Self {
            pane_index: 0,
            price_min: 0.0,
            price_max: 1_000_000.0,
            minimum_size: 0.0,
            maximum_size: 1_000.0,
            bid_rgba: [38, 166, 154, 220],
            ask_rgba: [239, 83, 80, 220],
            opacity: 0.72,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DepthEventLayerOptions {
    pub pane_index: usize,
    pub max_markers: usize,
}

impl Default for DepthEventLayerOptions {
    fn default() -> Self {
        Self {
            pane_index: 0,
            max_markers: 2_048,
        }
    }
}

/// One merged right-edge depth-profile row covering whole ticks `[first_tick, first_tick + ticks)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DepthProfileRow {
    pub(crate) first_tick: i64,
    pub(crate) bid: Option<f64>,
    pub(crate) ask: Option<f64>,
}

/// Current-book bars anchored at a pane's right edge: one bar per price level, its length
/// proportional to the resting size ("DOM on chart").
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DepthProfileOptions {
    pub pane_index: usize,
    pub levels_per_side: usize,
    /// Length (CSS px) of the largest drawn level; every other bar scales against it.
    pub max_width: f64,
    /// Bar colors; `None` follows the painted surface's `--book-bid-fill` (bid) and
    /// `--book-ask-fill` (ask) tokens.
    pub bid_rgba: Option<[u8; 4]>,
    pub ask_rgba: Option<[u8; 4]>,
    /// Multiplies the bar color's alpha.
    pub opacity: f32,
    /// Prints each level's size inside its bar when the row is tall enough for the text.
    pub show_sizes: bool,
}

impl Default for DepthProfileOptions {
    fn default() -> Self {
        Self {
            pane_index: 0,
            levels_per_side: 40,
            max_width: 120.0,
            bid_rgba: None,
            ask_rgba: None,
            opacity: 1.0,
            show_sizes: true,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct DepthProfile {
    pub stream_id: u64,
    pub options: DepthProfileOptions,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct DepthEventLayer {
    pub stream_id: u64,
    pub options: DepthEventLayerOptions,
}

#[derive(Clone, Debug)]
pub(crate) struct DepthHeatmapColumn {
    pub start_micros: i64,
    pub image: RasterImage,
}

#[derive(Clone, Debug)]
pub(crate) struct DepthHeatmapChunk {
    pub start_micros: i64,
    pub bucket_starts: Vec<i64>,
    pub image: RasterImage,
}

#[derive(Clone, Debug)]
pub(crate) struct DepthHeatmap {
    pub id: u64,
    pub stream_id: u64,
    pub options: DepthHeatmapOptions,
    pub chunks: VecDeque<DepthHeatmapChunk>,
    pub active: Option<DepthHeatmapColumn>,
    history_signature: Option<(usize, i64, i64)>,
    next_image_revision: u64,
}

impl DepthHeatmap {
    fn new(id: u64, stream_id: u64, options: DepthHeatmapOptions) -> Self {
        Self {
            id,
            stream_id,
            options,
            chunks: VecDeque::new(),
            active: None,
            history_signature: None,
            next_image_revision: 1,
        }
    }

    fn image_key(&mut self) -> u64 {
        let revision = self.next_image_revision;
        self.next_image_revision = self.next_image_revision.saturating_add(1);
        (self.id << 32) | revision.min(u64::from(u32::MAX))
    }

    fn column(
        &mut self,
        book: &DepthBook,
        bucket: &DepthBucket,
    ) -> Result<DepthHeatmapColumn, DepthError> {
        let tick_size = book.options.tick_size;
        let first_tick = price_tick(tick_size, self.options.price_min)
            .map_err(|_| DepthError::InvalidOptions)?;
        let last_tick = price_tick(tick_size, self.options.price_max)
            .map_err(|_| DepthError::InvalidOptions)?;
        let rows = last_tick
            .checked_sub(first_tick)
            .and_then(|span| span.checked_add(1))
            .and_then(|rows| usize::try_from(rows).ok())
            .filter(|&rows| rows != 0 && rows <= MAX_DEPTH_HEATMAP_ROWS)
            .ok_or(DepthError::InvalidOptions)?;
        let mut pixels = vec![0_u8; rows.saturating_mul(4)];
        for (side, levels) in [
            (DepthSide::Bid, &bucket.bids),
            (DepthSide::Ask, &bucket.asks),
        ] {
            let color = match side {
                DepthSide::Bid => self.options.bid_rgba,
                DepthSide::Ask => self.options.ask_rgba,
            };
            for level in levels {
                if level.size < self.options.minimum_size {
                    continue;
                }
                let Ok(tick) = price_tick(tick_size, level.price) else {
                    continue;
                };
                let Some(row) = tick
                    .checked_sub(first_tick)
                    .and_then(|row| usize::try_from(row).ok())
                    .filter(|&row| row < rows)
                else {
                    continue;
                };
                let intensity = ((level.size - self.options.minimum_size)
                    / (self.options.maximum_size - self.options.minimum_size))
                    .clamp(0.0, 1.0);
                let offset = (rows - 1 - row) * 4;
                pixels[offset..offset + 3].copy_from_slice(&color[..3]);
                pixels[offset + 3] = (f64::from(color[3]) * intensity).round() as u8;
            }
        }
        let key = self.image_key();
        Ok(DepthHeatmapColumn {
            start_micros: bucket.start_micros,
            image: RasterImage {
                key,
                width: 1,
                height: rows as u32,
                pixels: Arc::from(pixels),
            },
        })
    }

    fn chunk(
        &mut self,
        book: &DepthBook,
        chunk_start_micros: i64,
        buckets: &[&DepthBucket],
    ) -> Result<DepthHeatmapChunk, DepthError> {
        let rows = self.row_count(book)?;
        let mut pixels = vec![
            0_u8;
            rows.saturating_mul(DEPTH_HEATMAP_CHUNK_COLUMNS)
                .saturating_mul(4)
        ];
        let interval = book.options.history_bucket_micros;
        for bucket in buckets {
            let offset = bucket
                .start_micros
                .saturating_sub(chunk_start_micros)
                .div_euclid(interval);
            let Ok(column) = usize::try_from(offset) else {
                continue;
            };
            if column >= DEPTH_HEATMAP_CHUNK_COLUMNS {
                continue;
            }
            self.paint_bucket(
                book,
                bucket,
                rows,
                column,
                DEPTH_HEATMAP_CHUNK_COLUMNS,
                &mut pixels,
            )?;
        }
        let key = self.image_key();
        Ok(DepthHeatmapChunk {
            start_micros: chunk_start_micros,
            bucket_starts: buckets.iter().map(|bucket| bucket.start_micros).collect(),
            image: RasterImage {
                key,
                width: DEPTH_HEATMAP_CHUNK_COLUMNS as u32,
                height: rows as u32,
                pixels: Arc::from(pixels),
            },
        })
    }

    /// Prices of the image's bottom and top edges. Each row spans half a tick either side of
    /// its tick price, the same rows depth profiles draw.
    pub(crate) fn price_span(&self, tick_size: f64) -> Option<(f64, f64)> {
        let first = price_tick(tick_size, self.options.price_min).ok()?;
        let last = price_tick(tick_size, self.options.price_max).ok()?;
        Some((
            (first as f64 - 0.5) * tick_size,
            (last as f64 + 0.5) * tick_size,
        ))
    }

    fn row_count(&self, book: &DepthBook) -> Result<usize, DepthError> {
        let first_tick = price_tick(book.options.tick_size, self.options.price_min)
            .map_err(|_| DepthError::InvalidOptions)?;
        let last_tick = price_tick(book.options.tick_size, self.options.price_max)
            .map_err(|_| DepthError::InvalidOptions)?;
        last_tick
            .checked_sub(first_tick)
            .and_then(|span| span.checked_add(1))
            .and_then(|rows| usize::try_from(rows).ok())
            .filter(|&rows| rows != 0 && rows <= MAX_DEPTH_HEATMAP_ROWS)
            .ok_or(DepthError::InvalidOptions)
    }

    fn paint_bucket(
        &self,
        book: &DepthBook,
        bucket: &DepthBucket,
        rows: usize,
        column: usize,
        stride: usize,
        pixels: &mut [u8],
    ) -> Result<(), DepthError> {
        let tick_size = book.options.tick_size;
        let first_tick = price_tick(tick_size, self.options.price_min)
            .map_err(|_| DepthError::InvalidOptions)?;
        for (side, levels) in [
            (DepthSide::Bid, &bucket.bids),
            (DepthSide::Ask, &bucket.asks),
        ] {
            let color = match side {
                DepthSide::Bid => self.options.bid_rgba,
                DepthSide::Ask => self.options.ask_rgba,
            };
            for level in levels {
                if level.size < self.options.minimum_size {
                    continue;
                }
                let Ok(tick) = price_tick(tick_size, level.price) else {
                    continue;
                };
                let Some(row) = tick
                    .checked_sub(first_tick)
                    .and_then(|row| usize::try_from(row).ok())
                    .filter(|&row| row < rows)
                else {
                    continue;
                };
                let intensity = ((level.size - self.options.minimum_size)
                    / (self.options.maximum_size - self.options.minimum_size))
                    .clamp(0.0, 1.0);
                let offset = ((rows - 1 - row) * stride + column) * 4;
                pixels[offset..offset + 3].copy_from_slice(&color[..3]);
                pixels[offset + 3] = (f64::from(color[3]) * intensity).round() as u8;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DepthOptions {
    pub tick_size: f64,
    pub max_levels_per_side: usize,
    pub history_bucket_micros: i64,
    pub max_history_buckets: usize,
    pub max_history_cells: usize,
    pub max_event_markers: usize,
}

impl Default for DepthOptions {
    fn default() -> Self {
        Self {
            tick_size: 0.25,
            max_levels_per_side: 4_096,
            history_bucket_micros: 100_000,
            max_history_buckets: 3_600,
            max_history_cells: 500_000,
            max_event_markers: 4_096,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepthError {
    InvalidStreamKey,
    StreamCapacity,
    UnknownStream(u64),
    InvalidOptions,
    InvalidTimestamp { index: usize },
    InvalidPrice { index: usize },
    OffGridPrice { index: usize },
    InvalidSize { index: usize },
    InvalidOrderCount { index: usize },
    DuplicateLevel { index: usize },
    CrossedSnapshot,
    LevelCapacity { side: DepthSide },
    BatchCapacity,
    StaleSequence,
    SequenceGap(DepthResyncRequest),
    ResyncRequired(DepthResyncRequest),
}

impl core::fmt::Display for DepthError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidStreamKey => write!(f, "depth stream key is empty or too long"),
            Self::StreamCapacity => write!(f, "depth stream capacity is exhausted"),
            Self::UnknownStream(id) => write!(f, "unknown depth stream {id}"),
            Self::InvalidOptions => write!(f, "depth options are invalid"),
            Self::InvalidTimestamp { index } => {
                write!(f, "depth row {index} has an invalid timestamp")
            }
            Self::InvalidPrice { index } => write!(f, "depth row {index} has an invalid price"),
            Self::OffGridPrice { index } => {
                write!(f, "depth row {index} price is not aligned to tick_size")
            }
            Self::InvalidSize { index } => write!(f, "depth row {index} has an invalid size"),
            Self::InvalidOrderCount { index } => {
                write!(f, "depth row {index} has an invalid order count")
            }
            Self::DuplicateLevel { index } => {
                write!(f, "depth row {index} duplicates a price level")
            }
            Self::CrossedSnapshot => write!(f, "depth snapshot is crossed or locked"),
            Self::LevelCapacity { side } => write!(f, "{side:?} depth level capacity is exhausted"),
            Self::BatchCapacity => write!(f, "depth update batch exceeds the bounded row limit"),
            Self::StaleSequence => write!(f, "depth sequence is stale or not increasing"),
            Self::SequenceGap(request) => write!(
                f,
                "depth sequence gap: expected previous {}, received previous {} for sequence {}",
                request.expected_previous_sequence,
                request.received_previous_sequence,
                request.received_sequence
            ),
            Self::ResyncRequired(request) => write!(
                f,
                "depth snapshot resync is required after sequence {}",
                request.expected_previous_sequence
            ),
        }
    }
}

impl crate::ChartEngine {
    /// Return the existing stream for `key`, or create its one canonical bounded book.
    pub fn add_depth_stream(
        &mut self,
        key: &str,
        options: DepthOptions,
    ) -> Result<u64, DepthError> {
        if key.is_empty() || key.len() > MAX_DEPTH_STREAM_KEY_BYTES {
            return Err(DepthError::InvalidStreamKey);
        }
        if let Some(&id) = self.depth_stream_keys.get(key) {
            let book = self
                .depth_streams
                .get(&id)
                .ok_or(DepthError::UnknownStream(id))?;
            if book.options() != options {
                return Err(DepthError::InvalidOptions);
            }
            return Ok(id);
        }
        if self.depth_streams.len() >= MAX_DEPTH_STREAMS {
            return Err(DepthError::StreamCapacity);
        }
        let book = DepthBook::new(options)?;
        let id = self.next_depth_stream_id;
        self.next_depth_stream_id = self.next_depth_stream_id.saturating_add(1).max(1);
        self.depth_streams.insert(id, book);
        self.depth_stream_keys.insert(key.to_owned(), id);
        Ok(id)
    }

    pub fn depth_book(&self, stream_id: u64) -> Option<&DepthBook> {
        self.depth_streams.get(&stream_id)
    }

    pub fn depth_stream_id(&self, key: &str) -> Option<u64> {
        self.depth_stream_keys.get(key).copied()
    }

    pub fn remove_depth_stream(&mut self, stream_id: u64) -> bool {
        if self.depth_streams.remove(&stream_id).is_none() {
            return false;
        }
        self.depth_stream_keys.retain(|_, id| *id != stream_id);
        self.depth_heatmaps
            .retain(|_, heatmap| heatmap.stream_id != stream_id);
        self.depth_event_layers
            .retain(|_, layer| layer.stream_id != stream_id);
        self.depth_profiles
            .retain(|_, profile| profile.stream_id != stream_id);
        self.prune_depth_interaction();
        self.invalidate_depth_profiles();
        true
    }

    pub fn set_depth_snapshot(
        &mut self,
        stream_id: u64,
        snapshot: DepthSnapshot,
    ) -> Result<(), DepthError> {
        self.depth_streams
            .get_mut(&stream_id)
            .ok_or(DepthError::UnknownStream(stream_id))?
            .set_snapshot(snapshot)?;
        self.refresh_depth_heatmaps(stream_id)?;
        self.invalidate_frame_scene();
        Ok(())
    }

    pub fn update_depth(&mut self, stream_id: u64, update: DepthUpdate) -> Result<(), DepthError> {
        self.depth_streams
            .get_mut(&stream_id)
            .ok_or(DepthError::UnknownStream(stream_id))?
            .apply_update(update)?;
        self.refresh_depth_heatmaps(stream_id)?;
        self.invalidate_frame_scene();
        Ok(())
    }

    pub fn update_depth_batch(
        &mut self,
        stream_id: u64,
        updates: &[DepthUpdate],
    ) -> Result<usize, DepthError> {
        let accepted = self
            .depth_streams
            .get_mut(&stream_id)
            .ok_or(DepthError::UnknownStream(stream_id))?
            .apply_updates(updates)?;
        if accepted != 0 {
            self.refresh_depth_heatmaps(stream_id)?;
            self.invalidate_frame_scene();
        }
        Ok(accepted)
    }

    pub fn set_depth_microstructure_events(
        &mut self,
        stream_id: u64,
        events: Vec<DepthMicrostructureEvent>,
    ) -> Result<(), DepthError> {
        self.depth_streams
            .get_mut(&stream_id)
            .ok_or(DepthError::UnknownStream(stream_id))?
            .set_microstructure_events(events)?;
        self.invalidate_frame_scene();
        Ok(())
    }

    pub fn push_depth_microstructure_event(
        &mut self,
        stream_id: u64,
        event: DepthMicrostructureEvent,
    ) -> Result<(), DepthError> {
        self.depth_streams
            .get_mut(&stream_id)
            .ok_or(DepthError::UnknownStream(stream_id))?
            .push_microstructure_event(event)?;
        self.invalidate_frame_scene();
        Ok(())
    }

    pub fn add_depth_heatmap(
        &mut self,
        stream_id: u64,
        options: DepthHeatmapOptions,
    ) -> Result<u64, DepthError> {
        if !self.depth_streams.contains_key(&stream_id)
            || options.pane_index >= self.panes.len()
            || !options.price_min.is_finite()
            || !options.price_max.is_finite()
            || options.price_min >= options.price_max
            || !options.minimum_size.is_finite()
            || !options.maximum_size.is_finite()
            || options.minimum_size < 0.0
            || options.maximum_size <= options.minimum_size
            || !options.opacity.is_finite()
            || !(0.0..=1.0).contains(&options.opacity)
            || self.depth_heatmaps.len() >= MAX_DEPTH_HEATMAPS
        {
            return Err(DepthError::InvalidOptions);
        }
        let id = self.next_depth_heatmap_id;
        self.next_depth_heatmap_id = self.next_depth_heatmap_id.saturating_add(1).max(1);
        self.depth_heatmaps
            .insert(id, DepthHeatmap::new(id, stream_id, options));
        self.refresh_depth_heatmap(id)?;
        self.invalidate_frame_scene();
        Ok(id)
    }

    pub fn remove_depth_heatmap(&mut self, id: u64) -> bool {
        let removed = self.depth_heatmaps.remove(&id).is_some();
        if removed {
            self.invalidate_frame_scene();
        }
        removed
    }

    pub fn add_depth_event_layer(
        &mut self,
        stream_id: u64,
        options: DepthEventLayerOptions,
    ) -> Result<u64, DepthError> {
        if !self.depth_streams.contains_key(&stream_id)
            || options.pane_index >= self.panes.len()
            || options.max_markers == 0
            || options.max_markers > MAX_DEPTH_EVENT_MARKERS
            || self.depth_event_layers.len() >= MAX_DEPTH_EVENT_LAYERS
        {
            return Err(DepthError::InvalidOptions);
        }
        let id = self.next_depth_event_layer_id;
        self.next_depth_event_layer_id = self.next_depth_event_layer_id.saturating_add(1).max(1);
        self.depth_event_layers
            .insert(id, DepthEventLayer { stream_id, options });
        self.invalidate_frame_scene();
        Ok(id)
    }

    pub fn remove_depth_event_layer(&mut self, id: u64) -> bool {
        let removed = self.depth_event_layers.remove(&id).is_some();
        if removed {
            self.invalidate_frame_scene();
        }
        removed
    }

    /// Draw the stream's current book as right-edge bars on a pane. The bars read the canonical
    /// book at frame time, so they follow every snapshot, update and replay clock change.
    pub fn add_depth_profile(
        &mut self,
        stream_id: u64,
        options: DepthProfileOptions,
    ) -> Result<u64, DepthError> {
        if !self.depth_streams.contains_key(&stream_id)
            || !self.valid_depth_profile_options(options)
            || self.depth_profiles.len() >= MAX_DEPTH_PROFILES
        {
            return Err(DepthError::InvalidOptions);
        }
        let id = self.next_depth_profile_id;
        self.next_depth_profile_id = self.next_depth_profile_id.saturating_add(1).max(1);
        self.depth_profiles
            .insert(id, DepthProfile { stream_id, options });
        self.invalidate_depth_profiles();
        Ok(id)
    }

    /// Restyle an existing depth profile in place; it keeps reading the same stream.
    pub fn set_depth_profile_options(
        &mut self,
        id: u64,
        options: DepthProfileOptions,
    ) -> Result<(), DepthError> {
        if !self.valid_depth_profile_options(options) {
            return Err(DepthError::InvalidOptions);
        }
        let profile = self
            .depth_profiles
            .get_mut(&id)
            .ok_or(DepthError::InvalidOptions)?;
        if profile.options != options {
            profile.options = options;
            self.invalidate_depth_profiles();
        }
        Ok(())
    }

    fn valid_depth_profile_options(&self, options: DepthProfileOptions) -> bool {
        options.pane_index < self.panes.len()
            && options.levels_per_side > 0
            && options.levels_per_side <= MAX_DEPTH_PROFILE_LEVELS_PER_SIDE
            && options.max_width.is_finite()
            && options.max_width > 0.0
            && options.opacity.is_finite()
            && (0.0..=1.0).contains(&options.opacity)
    }

    pub fn remove_depth_profile(&mut self, id: u64) -> bool {
        let removed = self.depth_profiles.remove(&id).is_some();
        if removed {
            self.prune_depth_interaction();
            self.invalidate_depth_profiles();
        }
        removed
    }

    /// A depth profile was added, removed, restyled, or moved between panes. Besides the scene,
    /// the price axis rebuilds its layout because a pane carrying a profile drops its last-value
    /// title chips.
    fn invalidate_depth_profiles(&mut self) {
        self.invalidate_frame_scene();
        self.invalidate_frame_layout_and_axis();
    }

    /// Whether a depth profile draws on pane `pane_index`. Such a pane hides every last-value
    /// title chip so the right-edge book is not covered by name labels.
    pub(crate) fn pane_has_depth_profile(&self, pane_index: usize) -> bool {
        self.depth_profiles
            .values()
            .any(|profile| profile.options.pane_index == pane_index)
    }

    /// Re-home depth layers after a pane removal, swap, or move so they stay with their pane.
    pub(crate) fn remap_depth_panes(&mut self, map: impl Fn(usize) -> usize) {
        for profile in self.depth_profiles.values_mut() {
            profile.options.pane_index = map(profile.options.pane_index);
        }
        for heatmap in self.depth_heatmaps.values_mut() {
            heatmap.options.pane_index = map(heatmap.options.pane_index);
        }
        for layer in self.depth_event_layers.values_mut() {
            layer.options.pane_index = map(layer.options.pane_index);
        }
    }

    /// Whether a depth profile still exists on a live pane (a removed pane leaves its profiles
    /// pane-less until the host re-homes or removes them).
    fn depth_profile_exists(&self, id: u64) -> bool {
        self.depth_profiles
            .get(&id)
            .is_some_and(|profile| profile.options.pane_index < self.panes.len())
    }

    /// Drop selection and hover that point at a removed or pane-less depth profile.
    pub(crate) fn prune_depth_interaction(&mut self) {
        if self
            .selected_depth_profile
            .is_some_and(|id| !self.depth_profile_exists(id))
        {
            self.clear_depth_selection();
        }
        if self
            .hovered_depth_profile
            .is_some_and(|id| !self.depth_profile_exists(id))
        {
            self.hovered_depth_profile = None;
        }
    }

    /// The selected depth profile. Selecting a depth profile clears series, drawing,
    /// general-series, and volume-profile selection; any of those selections clears it. Depth
    /// heatmaps are never selectable.
    pub fn selected_depth_profile(&self) -> Option<u64> {
        self.selected_depth_profile
            .filter(|&id| self.depth_profile_exists(id))
    }

    /// Select a depth profile, or with `None` clear a selected one. Returns `false` for an
    /// unknown id.
    pub fn set_selected_depth_profile(&mut self, id: Option<u64>) -> bool {
        match id {
            Some(id) => self.select_depth_profile(id),
            None => {
                if self.selected_depth_profile().is_some() {
                    self.clear_depth_selection();
                }
                true
            }
        }
    }

    pub(crate) fn select_depth_profile(&mut self, id: u64) -> bool {
        if !self.depth_profile_exists(id) {
            return false;
        }
        self.set_selected_series(None);
        self.set_selected_drawing(None);
        self.clear_general_selection();
        self.clear_volume_profile_selection();
        if self.selected_depth_profile != Some(id) {
            self.selected_depth_profile = Some(id);
            self.invalidate_frame_overlay();
        }
        true
    }

    /// Returns whether a depth profile was selected.
    pub(crate) fn clear_depth_selection(&mut self) -> bool {
        let selected = self.selected_depth_profile.take().is_some();
        if selected {
            self.invalidate_frame_overlay();
        }
        selected
    }

    pub(crate) fn hovered_depth_profile(&self) -> Option<u64> {
        self.hovered_depth_profile
            .filter(|&id| self.depth_profile_exists(id))
    }

    pub(crate) fn set_hovered_depth_profile(&mut self, id: Option<u64>) {
        self.hovered_depth_profile = id;
    }

    /// Ids of the depth profiles drawn on a pane, in paint order (lowest first).
    pub(crate) fn depth_profile_ids(&self, pane_index: usize) -> Vec<u64> {
        let mut ids = self
            .depth_profiles
            .iter()
            .filter(|(_, profile)| profile.options.pane_index == pane_index)
            .map(|(&id, _)| id)
            .collect::<Vec<_>>();
        ids.sort_unstable();
        ids
    }

    /// Ids of the depth heatmaps drawn on a pane, in paint order (lowest first).
    pub(crate) fn depth_heatmap_ids(&self, pane_index: usize) -> Vec<u64> {
        let mut ids = self
            .depth_heatmaps
            .iter()
            .filter(|(_, heatmap)| heatmap.options.pane_index == pane_index)
            .map(|(&id, _)| id)
            .collect::<Vec<_>>();
        ids.sort_unstable();
        ids
    }

    /// The topmost depth profile whose painted bar contains `(x, y)` (chart CSS px). Hits use
    /// the frame's own device-pixel bars, so a bar is hittable exactly where it is drawn.
    pub fn depth_profile_at(&self, x: f64, y: f64) -> Option<u64> {
        // Rows can be a single device pixel tall; keep a one-CSS-pixel band hittable.
        const ROW_TOLERANCE: f64 = 0.5;
        if !x.is_finite() || !y.is_finite() || x < 0.0 || x > self.pane_w {
            return None;
        }
        let pane = self.pane_at_y(y)?;
        let (hpr, vpr) = self.frame_pixel_ratios();
        let pane_w_px = (self.pane_w * hpr).round().max(1.0) as i32;
        let (px, py, tolerance) = (x * hpr, y * vpr, ROW_TOLERANCE * vpr);
        self.depth_profile_ids(pane).into_iter().rev().find(|id| {
            let mut hit = false;
            self.for_each_depth_profile_bar(&self.depth_profiles[id], pane_w_px, hpr, vpr, |bar| {
                let rect = bar.rect;
                hit |= px >= f64::from(rect.x)
                    && px <= f64::from(rect.x + rect.w)
                    && py >= f64::from(rect.y) - tolerance
                    && py <= f64::from(rect.y + rect.h) + tolerance;
            });
            hit
        })
    }

    /// Selection anchors (chart CSS px) for the selected depth profile on `pane_index`: its bar
    /// tips at the outer rows and at the touch.
    pub(crate) fn depth_selection_anchor_points(&self, pane_index: usize) -> Vec<(f64, f64)> {
        let Some(profile) = self
            .selected_depth_profile()
            .and_then(|id| self.depth_profiles.get(&id))
            .filter(|profile| profile.options.pane_index == pane_index)
        else {
            return Vec::new();
        };
        let (hpr, vpr) = self.frame_pixel_ratios();
        let pane_w_px = (self.pane_w * hpr).round().max(1.0) as i32;
        let mut first = None;
        let mut last = None;
        let mut best_ask = None;
        let mut best_bid = None;
        self.for_each_depth_profile_bar(profile, pane_w_px, hpr, vpr, |bar| {
            let tip = (
                f64::from(bar.rect.x) / hpr,
                (f64::from(bar.rect.y) + f64::from(bar.rect.h) / 2.0) / vpr,
            );
            first.get_or_insert(tip);
            last = Some(tip);
            // Rows run from the highest price down: the last ask and first bid touch.
            if bar.ask {
                best_ask = Some(tip);
            } else {
                best_bid.get_or_insert(tip);
            }
        });
        let mut points = Vec::with_capacity(4);
        for point in [first, best_ask, best_bid, last].into_iter().flatten() {
            if !points.contains(&point) {
                points.push(point);
            }
        }
        points
    }

    fn refresh_depth_heatmaps(&mut self, stream_id: u64) -> Result<(), DepthError> {
        let ids = self
            .depth_heatmaps
            .iter()
            .filter_map(|(&id, heatmap)| (heatmap.stream_id == stream_id).then_some(id))
            .collect::<Vec<_>>();
        for id in ids {
            self.refresh_depth_heatmap(id)?;
        }
        Ok(())
    }

    pub(crate) fn refresh_all_depth_heatmaps(&mut self) -> Result<(), DepthError> {
        let ids = self.depth_heatmaps.keys().copied().collect::<Vec<_>>();
        for id in ids {
            self.refresh_depth_heatmap(id)?;
        }
        Ok(())
    }

    fn refresh_depth_heatmap(&mut self, id: u64) -> Result<(), DepthError> {
        let mut heatmap = self
            .depth_heatmaps
            .remove(&id)
            .ok_or(DepthError::InvalidOptions)?;
        let result = (|| {
            let book = self
                .depth_streams
                .get(&heatmap.stream_id)
                .ok_or(DepthError::UnknownStream(heatmap.stream_id))?;
            let cutoff = book.replay_clock_micros;
            let desired = book.history.iter().filter(|bucket| {
                cutoff.is_none_or(|clock| {
                    bucket.start_micros + book.options.history_bucket_micros <= clock
                })
            });
            let signature = {
                let mut count = 0usize;
                let mut first = 0i64;
                let mut last = 0i64;
                for bucket in desired.clone() {
                    if count == 0 {
                        first = bucket.start_micros;
                    }
                    last = bucket.start_micros;
                    count += 1;
                }
                (count != 0).then_some((count, first, last))
            };
            if heatmap.history_signature != signature {
                let interval = book.options.history_bucket_micros;
                let chunk_span = interval.saturating_mul(DEPTH_HEATMAP_CHUNK_COLUMNS as i64);
                let mut groups = BTreeMap::<i64, Vec<&DepthBucket>>::new();
                for bucket in desired {
                    let chunk_start = bucket.start_micros.div_euclid(chunk_span) * chunk_span;
                    groups.entry(chunk_start).or_default().push(bucket);
                }
                let previous = core::mem::take(&mut heatmap.chunks)
                    .into_iter()
                    .map(|chunk| (chunk.start_micros, chunk))
                    .collect::<BTreeMap<_, _>>();
                for (chunk_start, buckets) in groups {
                    let bucket_starts = buckets
                        .iter()
                        .map(|bucket| bucket.start_micros)
                        .collect::<Vec<_>>();
                    let chunk = previous
                        .get(&chunk_start)
                        .filter(|chunk| chunk.bucket_starts == bucket_starts)
                        .cloned()
                        .map_or_else(|| heatmap.chunk(book, chunk_start, &buckets), Ok)?;
                    heatmap.chunks.push_back(chunk);
                }
                heatmap.history_signature = signature;
            }
            let view = book.view();
            heatmap.active = view
                .active_bucket_start
                .map(|start_micros| {
                    let bucket = DepthBucket {
                        start_micros,
                        bids: view.canonical_levels(DepthSide::Bid),
                        asks: view.canonical_levels(DepthSide::Ask),
                    };
                    heatmap.column(book, &bucket)
                })
                .transpose()?;
            Ok(())
        })();
        self.depth_heatmaps.insert(id, heatmap);
        result
    }

    pub(crate) fn depth_capacity_bytes(&self) -> usize {
        let streams = self
            .depth_streams
            .values()
            .map(DepthBook::capacity_bytes)
            .sum::<usize>();
        let keys = self
            .depth_stream_keys
            .keys()
            .map(String::capacity)
            .sum::<usize>();
        let heatmaps = self
            .depth_heatmaps
            .values()
            .map(|heatmap| {
                heatmap.chunks.capacity() * core::mem::size_of::<DepthHeatmapChunk>()
                    + heatmap
                        .chunks
                        .iter()
                        .map(|chunk| {
                            chunk.bucket_starts.capacity() * core::mem::size_of::<i64>()
                                + chunk.image.pixels.len()
                        })
                        .sum::<usize>()
                    + heatmap
                        .active
                        .as_ref()
                        .map_or(0, |column| column.image.pixels.len())
            })
            .sum::<usize>();
        streams + keys + heatmaps
    }
}

impl std::error::Error for DepthError {}

fn depth_bucket_capacity_bytes(bucket: &DepthBucket) -> usize {
    (bucket.bids.capacity() + bucket.asks.capacity()) * core::mem::size_of::<DepthLevel>()
}

fn depth_snapshot_capacity_bytes(snapshot: &DepthSnapshot) -> usize {
    (snapshot.bids.capacity() + snapshot.asks.capacity()) * core::mem::size_of::<DepthLevel>()
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct StoredLevel {
    size: f64,
    order_count: Option<u32>,
}

#[derive(Clone, Debug)]
enum DepthTapeEvent {
    Snapshot(DepthSnapshot),
    Update(DepthUpdate),
}

impl DepthTapeEvent {
    fn timestamp_micros(&self) -> i64 {
        match self {
            Self::Snapshot(snapshot) => snapshot.timestamp_micros,
            Self::Update(update) => update.timestamp_micros,
        }
    }
}

#[derive(Clone, Debug)]
struct DepthReplayCheckpoint {
    event_count: usize,
    snapshot: DepthSnapshot,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct DepthReplayStats {
    pub visible_events: usize,
    pub rebuilt_events: usize,
    pub checkpoint_event_count: usize,
}

#[derive(Clone, Debug)]
pub struct DepthBook {
    options: DepthOptions,
    bids: BTreeMap<i64, StoredLevel>,
    asks: BTreeMap<i64, StoredLevel>,
    last_sequence: Option<u64>,
    last_timestamp_micros: Option<i64>,
    active_bucket_start: Option<i64>,
    history: VecDeque<DepthBucket>,
    history_cells: usize,
    events: VecDeque<DepthMicrostructureEvent>,
    tape: Vec<DepthTapeEvent>,
    replay_checkpoints: VecDeque<DepthReplayCheckpoint>,
    replay_clock_micros: Option<i64>,
    replay_projection: Option<Box<DepthBook>>,
    pending_resync: Option<DepthResyncRequest>,
}

impl DepthBook {
    pub fn new(options: DepthOptions) -> Result<Self, DepthError> {
        if !options.tick_size.is_finite()
            || options.tick_size <= 0.0
            || options.max_levels_per_side == 0
            || options.max_levels_per_side > MAX_DEPTH_LEVELS_PER_SIDE
            || options.history_bucket_micros <= 0
            || options.max_history_buckets == 0
            || options.max_history_buckets > MAX_DEPTH_HISTORY_BUCKETS
            || options.max_history_cells == 0
            || options.max_history_cells > MAX_DEPTH_HISTORY_CELLS
            || options.max_event_markers == 0
            || options.max_event_markers > MAX_DEPTH_EVENT_MARKERS
        {
            return Err(DepthError::InvalidOptions);
        }
        Ok(Self {
            options,
            bids: BTreeMap::new(),
            asks: BTreeMap::new(),
            last_sequence: None,
            last_timestamp_micros: None,
            active_bucket_start: None,
            history: VecDeque::with_capacity(options.max_history_buckets.min(256)),
            history_cells: 0,
            events: VecDeque::with_capacity(options.max_event_markers.min(256)),
            tape: Vec::new(),
            replay_checkpoints: VecDeque::new(),
            replay_clock_micros: None,
            replay_projection: None,
            pending_resync: None,
        })
    }

    pub fn options(&self) -> DepthOptions {
        self.options
    }

    pub fn capacity_bytes(&self) -> usize {
        let levels =
            (self.bids.len() + self.asks.len()) * core::mem::size_of::<(i64, StoredLevel)>();
        let history = self.history.capacity() * core::mem::size_of::<DepthBucket>()
            + self
                .history
                .iter()
                .map(depth_bucket_capacity_bytes)
                .sum::<usize>();
        let events = self.events.capacity() * core::mem::size_of::<DepthMicrostructureEvent>()
            + self
                .events
                .iter()
                .filter_map(|event| event.host_label.as_ref())
                .map(String::capacity)
                .sum::<usize>();
        let tape = self.tape.capacity() * core::mem::size_of::<DepthTapeEvent>()
            + self
                .tape
                .iter()
                .map(|event| match event {
                    DepthTapeEvent::Snapshot(snapshot) => depth_snapshot_capacity_bytes(snapshot),
                    DepthTapeEvent::Update(_) => 0,
                })
                .sum::<usize>();
        let checkpoints = self.replay_checkpoints.capacity()
            * core::mem::size_of::<DepthReplayCheckpoint>()
            + self
                .replay_checkpoints
                .iter()
                .map(|checkpoint| depth_snapshot_capacity_bytes(&checkpoint.snapshot))
                .sum::<usize>();
        levels
            + history
            + events
            + tape
            + checkpoints
            + self
                .replay_projection
                .as_deref()
                .map_or(0, DepthBook::capacity_bytes)
    }

    pub fn last_sequence(&self) -> Option<u64> {
        self.view().last_sequence
    }

    pub fn pending_resync(&self) -> Option<DepthResyncRequest> {
        self.pending_resync
    }

    pub fn replay_clock_micros(&self) -> Option<i64> {
        self.replay_clock_micros
    }

    pub fn set_replay_clock_micros(
        &mut self,
        clock_micros: Option<i64>,
    ) -> Result<DepthReplayStats, DepthError> {
        if let Some(clock) = clock_micros {
            validate_timestamp(clock, 0)?;
        }
        if self.replay_clock_micros == clock_micros {
            return Ok(DepthReplayStats {
                visible_events: self.visible_event_count(clock_micros),
                ..DepthReplayStats::default()
            });
        }
        self.replay_clock_micros = clock_micros;
        self.refresh_replay_projection()
    }

    pub fn history(&self) -> &VecDeque<DepthBucket> {
        &self.view().history
    }

    pub fn set_snapshot(&mut self, snapshot: DepthSnapshot) -> Result<(), DepthError> {
        self.set_snapshot_inner(snapshot, true)
    }

    fn set_snapshot_inner(
        &mut self,
        snapshot: DepthSnapshot,
        record: bool,
    ) -> Result<(), DepthError> {
        validate_timestamp(snapshot.timestamp_micros, 0)?;
        if self
            .last_sequence
            .is_some_and(|sequence| snapshot.sequence <= sequence)
            && self.pending_resync.is_none()
        {
            return Err(DepthError::StaleSequence);
        }
        let bids = self.validate_levels(DepthSide::Bid, &snapshot.bids)?;
        let asks = self.validate_levels(DepthSide::Ask, &snapshot.asks)?;
        if bids
            .keys()
            .next_back()
            .zip(asks.keys().next())
            .is_some_and(|(best_bid, best_ask)| best_bid >= best_ask)
        {
            return Err(DepthError::CrossedSnapshot);
        }
        self.roll_history(snapshot.timestamp_micros);
        let recorded = record.then(|| snapshot.clone());
        self.bids = bids;
        self.asks = asks;
        self.last_sequence = Some(snapshot.sequence);
        self.last_timestamp_micros = Some(snapshot.timestamp_micros);
        self.active_bucket_start = Some(self.bucket_start(snapshot.timestamp_micros));
        self.pending_resync = None;
        if let Some(snapshot) = recorded {
            self.tape.clear();
            self.tape.push(DepthTapeEvent::Snapshot(snapshot));
            self.replay_checkpoints.clear();
            self.refresh_replay_projection()?;
        }
        Ok(())
    }

    pub fn apply_update(&mut self, update: DepthUpdate) -> Result<(), DepthError> {
        self.apply_update_inner(update, true, true)
    }

    fn apply_update_inner(
        &mut self,
        update: DepthUpdate,
        record: bool,
        refresh_replay: bool,
    ) -> Result<(), DepthError> {
        if let Some(request) = self.pending_resync {
            return Err(DepthError::ResyncRequired(request));
        }
        validate_timestamp(update.timestamp_micros, 0)?;
        if self
            .last_timestamp_micros
            .is_some_and(|timestamp| update.timestamp_micros < timestamp)
            || update.sequence <= update.previous_sequence
        {
            return Err(DepthError::StaleSequence);
        }
        let expected = self.last_sequence.ok_or(DepthError::StaleSequence)?;
        if update.previous_sequence != expected {
            let request = DepthResyncRequest {
                expected_previous_sequence: expected,
                received_previous_sequence: update.previous_sequence,
                received_sequence: update.sequence,
            };
            self.pending_resync = Some(request);
            return Err(DepthError::SequenceGap(request));
        }
        let tick = validate_level(self.options.tick_size, update.level, 0, true)?;
        if record && self.tape.len() > MAX_DEPTH_REPLAY_UPDATES {
            let snapshot = self.canonical_snapshot();
            self.tape.clear();
            self.tape.push(DepthTapeEvent::Snapshot(snapshot));
            self.replay_checkpoints.clear();
        }
        self.roll_history(update.timestamp_micros);
        let levels = match update.side {
            DepthSide::Bid => &mut self.bids,
            DepthSide::Ask => &mut self.asks,
        };
        if update.level.size == 0.0 {
            levels.remove(&tick);
        } else {
            levels.insert(
                tick,
                StoredLevel {
                    size: update.level.size,
                    order_count: update.level.order_count,
                },
            );
            while levels.len() > self.options.max_levels_per_side {
                match update.side {
                    DepthSide::Bid => {
                        levels.pop_first();
                    }
                    DepthSide::Ask => {
                        levels.pop_last();
                    }
                }
            }
        }
        self.last_sequence = Some(update.sequence);
        self.last_timestamp_micros = Some(update.timestamp_micros);
        if record {
            self.tape.push(DepthTapeEvent::Update(update));
            if self
                .tape
                .len()
                .is_multiple_of(DEPTH_REPLAY_CHECKPOINT_INTERVAL)
            {
                self.replay_checkpoints.push_back(DepthReplayCheckpoint {
                    event_count: self.tape.len(),
                    snapshot: self.canonical_snapshot(),
                });
                while self.replay_checkpoints.len() > MAX_DEPTH_REPLAY_CHECKPOINTS {
                    self.replay_checkpoints.pop_front();
                }
            }
            if refresh_replay
                && self
                    .replay_clock_micros
                    .is_some_and(|clock| update.timestamp_micros <= clock)
            {
                self.refresh_replay_projection()?;
            }
        }
        Ok(())
    }

    pub fn apply_updates(&mut self, updates: &[DepthUpdate]) -> Result<usize, DepthError> {
        if updates.len() > MAX_DEPTH_BATCH_UPDATES {
            return Err(DepthError::BatchCapacity);
        }
        // Validate against a bounded copy of the live book, not the potentially much larger
        // history ring. History rolling cannot fail once sequence and level validation succeeds.
        let mut candidate = Self {
            options: self.options,
            bids: self.bids.clone(),
            asks: self.asks.clone(),
            last_sequence: self.last_sequence,
            last_timestamp_micros: self.last_timestamp_micros,
            active_bucket_start: self.active_bucket_start,
            history: VecDeque::new(),
            history_cells: 0,
            events: VecDeque::new(),
            tape: Vec::new(),
            replay_checkpoints: VecDeque::new(),
            replay_clock_micros: None,
            replay_projection: None,
            pending_resync: self.pending_resync,
        };
        for update in updates {
            candidate.apply_update_inner(*update, false, false)?;
        }
        for update in updates {
            self.apply_update_inner(*update, true, false)?;
        }
        if updates.last().is_some_and(|update| {
            self.replay_clock_micros
                .is_some_and(|clock| update.timestamp_micros <= clock)
        }) {
            self.refresh_replay_projection()?;
        }
        Ok(updates.len())
    }

    pub fn best_bid(&self) -> Option<DepthLevel> {
        self.view()
            .bids
            .last_key_value()
            .map(|(&tick, &level)| self.public_level(tick, level))
    }

    pub fn best_ask(&self) -> Option<DepthLevel> {
        self.view()
            .asks
            .first_key_value()
            .map(|(&tick, &level)| self.public_level(tick, level))
    }

    /// Reference touch price (best ask, falling back to best bid) without allocating a ladder.
    pub(crate) fn reference_price(&self) -> Option<f64> {
        let view = self.view();
        view.asks
            .first_key_value()
            .or_else(|| view.bids.last_key_value())
            .map(|(&tick, _)| tick as f64 * self.options.tick_size)
    }

    /// Merges resting levels into whole-tick buckets `[first_tick, first_tick + ticks_per_row)`
    /// across the full book before capping each side to `max_rows_per_side` drawn rows from the
    /// touch outward. Returned rows are ordered descending by price.
    pub(crate) fn merged_profile_rows(
        &self,
        ticks_per_row: i64,
        max_rows_per_side: usize,
    ) -> Vec<DepthProfileRow> {
        if ticks_per_row <= 0 || max_rows_per_side == 0 {
            return Vec::new();
        }
        let view = self.view();
        let mut ask_rows: Vec<(i64, f64)> = Vec::new();
        for (&tick, level) in &view.asks {
            let first_tick = tick.div_euclid(ticks_per_row) * ticks_per_row;
            if let Some((bucket, total)) = ask_rows.last_mut()
                && *bucket == first_tick
            {
                *total += level.size;
            } else if ask_rows.len() < max_rows_per_side {
                ask_rows.push((first_tick, level.size));
            } else {
                break;
            }
        }
        let mut bid_rows: Vec<(i64, f64)> = Vec::new();
        for (&tick, level) in view.bids.iter().rev() {
            let first_tick = tick.div_euclid(ticks_per_row) * ticks_per_row;
            if let Some((bucket, total)) = bid_rows.last_mut()
                && *bucket == first_tick
            {
                *total += level.size;
            } else if bid_rows.len() < max_rows_per_side {
                bid_rows.push((first_tick, level.size));
            } else {
                break;
            }
        }
        let mut rows = Vec::with_capacity(ask_rows.len() + bid_rows.len());
        for (first_tick, size) in ask_rows.into_iter().rev() {
            rows.push(DepthProfileRow {
                first_tick,
                bid: None,
                ask: Some(size),
            });
        }
        for (first_tick, size) in bid_rows {
            if let Some(last) = rows.last_mut()
                && last.first_tick == first_tick
            {
                last.bid = Some(size);
            } else {
                rows.push(DepthProfileRow {
                    first_tick,
                    bid: Some(size),
                    ask: None,
                });
            }
        }
        rows
    }

    pub fn size_at_price(&self, side: DepthSide, price: f64) -> Option<f64> {
        let tick = price_tick(self.options.tick_size, price).ok()?;
        let view = self.view();
        match side {
            DepthSide::Bid => view.bids.get(&tick),
            DepthSide::Ask => view.asks.get(&tick),
        }
        .map(|level| level.size)
    }

    pub fn cumulative_depth(&self, side: DepthSide, levels: usize) -> f64 {
        let view = self.view();
        match side {
            DepthSide::Bid => view
                .bids
                .values()
                .rev()
                .take(levels)
                .map(|level| level.size)
                .sum(),
            DepthSide::Ask => view
                .asks
                .values()
                .take(levels)
                .map(|level| level.size)
                .sum(),
        }
    }

    pub fn imbalance(&self, levels: usize) -> Option<f64> {
        let bid = self.cumulative_depth(DepthSide::Bid, levels);
        let ask = self.cumulative_depth(DepthSide::Ask, levels);
        let total = bid + ask;
        (total > 0.0).then_some((bid - ask) / total)
    }

    pub fn levels(&self, side: DepthSide) -> Vec<DepthLevel> {
        let view = self.view();
        let iter: Box<dyn Iterator<Item = (&i64, &StoredLevel)> + '_> = match side {
            DepthSide::Bid => Box::new(view.bids.iter().rev()),
            DepthSide::Ask => Box::new(view.asks.iter()),
        };
        iter.map(|(&tick, &level)| self.public_level(tick, level))
            .collect()
    }

    pub fn set_microstructure_events(
        &mut self,
        mut events: Vec<DepthMicrostructureEvent>,
    ) -> Result<(), DepthError> {
        if events.len() > self.options.max_event_markers {
            return Err(DepthError::BatchCapacity);
        }
        for (index, event) in events.iter().enumerate() {
            validate_event(self.options.tick_size, event, index)?;
        }
        events.sort_by_key(|event| event.timestamp_micros);
        self.events = events.into();
        Ok(())
    }

    pub fn push_microstructure_event(
        &mut self,
        event: DepthMicrostructureEvent,
    ) -> Result<(), DepthError> {
        validate_event(self.options.tick_size, &event, 0)?;
        if self
            .events
            .back()
            .is_some_and(|last| event.timestamp_micros < last.timestamp_micros)
        {
            return Err(DepthError::StaleSequence);
        }
        self.events.push_back(event);
        while self.events.len() > self.options.max_event_markers {
            self.events.pop_front();
        }
        Ok(())
    }

    pub fn microstructure_events_lod(
        &self,
        from_micros: i64,
        to_micros: i64,
        max_markers: usize,
    ) -> Vec<DepthEventCluster> {
        if max_markers == 0 || from_micros > to_micros {
            return Vec::new();
        }
        let visible = self
            .events
            .iter()
            .filter(|event| (from_micros..=to_micros).contains(&event.timestamp_micros))
            .cloned()
            .collect::<Vec<_>>();
        let chunk = visible.len().div_ceil(max_markers).max(1);
        visible
            .chunks(chunk)
            .map(|events| {
                let first = &events[0];
                let size = events.iter().map(|event| event.size).sum::<f64>();
                let price = events
                    .iter()
                    .map(|event| event.price * event.size)
                    .sum::<f64>()
                    / size;
                let kind = if events.iter().all(|event| event.kind == first.kind) {
                    first.kind
                } else {
                    DepthEventKind::Mixed
                };
                DepthEventCluster {
                    timestamp_micros: events
                        .last()
                        .map_or(first.timestamp_micros, |event| event.timestamp_micros),
                    price,
                    size,
                    side: events
                        .iter()
                        .all(|event| event.side == first.side)
                        .then_some(first.side)
                        .flatten(),
                    kind,
                    event_count: events.len().min(u32::MAX as usize) as u32,
                    host_label: events
                        .iter()
                        .all(|event| event.host_label == first.host_label)
                        .then(|| first.host_label.clone())
                        .flatten(),
                }
            })
            .collect()
    }

    /// A host-neutral DOM ladder view centered on the touch. Filtering happens while traversing
    /// the bounded book; it never creates a second mutable book model.
    pub fn ladder(
        &self,
        levels_per_side: usize,
        minimum_size: f64,
        max_distance_ticks: Option<u32>,
    ) -> Vec<DepthLadderRow> {
        if levels_per_side == 0 || !minimum_size.is_finite() || minimum_size < 0.0 {
            return Vec::new();
        }
        let view = self.view();
        let best_bid = view.bids.last_key_value().map(|(&tick, _)| tick);
        let best_ask = view.asks.first_key_value().map(|(&tick, _)| tick);
        let mut rows = BTreeMap::<i64, DepthLadderRow>::new();
        let mut bids = 0usize;
        for (&tick, level) in view.bids.iter().rev() {
            let Some(touch) = best_bid else { break };
            let distance = touch.saturating_sub(tick).max(0) as u64;
            if max_distance_ticks.is_some_and(|max| distance > u64::from(max)) {
                break;
            }
            if level.size < minimum_size {
                continue;
            }
            rows.insert(
                tick,
                DepthLadderRow {
                    price: tick as f64 * self.options.tick_size,
                    bid_size: Some(level.size),
                    ask_size: None,
                    bid_order_count: level.order_count,
                    ask_order_count: None,
                    distance_from_touch_ticks: distance.min(u64::from(u32::MAX)) as u32,
                },
            );
            bids += 1;
            if bids >= levels_per_side {
                break;
            }
        }
        let mut asks = 0usize;
        for (&tick, level) in &view.asks {
            let Some(touch) = best_ask else { break };
            let distance = tick.saturating_sub(touch).max(0) as u64;
            if max_distance_ticks.is_some_and(|max| distance > u64::from(max)) {
                break;
            }
            if level.size < minimum_size {
                continue;
            }
            rows.entry(tick)
                .and_modify(|row| {
                    row.ask_size = Some(level.size);
                    row.ask_order_count = level.order_count;
                    row.distance_from_touch_ticks = row
                        .distance_from_touch_ticks
                        .min(distance.min(u64::from(u32::MAX)) as u32);
                })
                .or_insert(DepthLadderRow {
                    price: tick as f64 * self.options.tick_size,
                    bid_size: None,
                    ask_size: Some(level.size),
                    bid_order_count: None,
                    ask_order_count: level.order_count,
                    distance_from_touch_ticks: distance.min(u64::from(u32::MAX)) as u32,
                });
            asks += 1;
            if asks >= levels_per_side {
                break;
            }
        }
        rows.into_values().rev().collect()
    }

    /// Book-imbalance and cumulative curves derived directly from the canonical live levels.
    pub fn study_snapshot(
        &self,
        levels_per_side: usize,
        minimum_size: f64,
        max_distance_ticks: Option<u32>,
    ) -> DepthStudySnapshot {
        let rows = self.ladder(levels_per_side, minimum_size, max_distance_ticks);
        let mut bid_total = 0.0;
        let mut ask_total = 0.0;
        let mut bid_cumulative = Vec::new();
        let mut ask_cumulative = Vec::new();
        for row in &rows {
            if let Some(size) = row.bid_size {
                bid_total += size;
                bid_cumulative.push(DepthLevel {
                    price: row.price,
                    size: bid_total,
                    order_count: row.bid_order_count,
                });
            }
        }
        for row in rows.iter().rev() {
            if let Some(size) = row.ask_size {
                ask_total += size;
                ask_cumulative.push(DepthLevel {
                    price: row.price,
                    size: ask_total,
                    order_count: row.ask_order_count,
                });
            }
        }
        let total = bid_total + ask_total;
        DepthStudySnapshot {
            sequence: self.view().last_sequence,
            best_bid: self.best_bid(),
            best_ask: self.best_ask(),
            bid_cumulative,
            ask_cumulative,
            imbalance: (total > 0.0).then_some((bid_total - ask_total) / total),
        }
    }

    fn validate_levels(
        &self,
        side: DepthSide,
        input: &[DepthLevel],
    ) -> Result<BTreeMap<i64, StoredLevel>, DepthError> {
        if input.len() > MAX_DEPTH_LEVELS_PER_SIDE {
            return Err(DepthError::LevelCapacity { side });
        }
        let mut output = BTreeMap::new();
        for (index, &level) in input.iter().enumerate() {
            let tick = validate_level(self.options.tick_size, level, index, false)?;
            if output
                .insert(
                    tick,
                    StoredLevel {
                        size: level.size,
                        order_count: level.order_count,
                    },
                )
                .is_some()
            {
                return Err(DepthError::DuplicateLevel { index });
            }
        }
        while output.len() > self.options.max_levels_per_side {
            match side {
                DepthSide::Bid => {
                    output.pop_first();
                }
                DepthSide::Ask => {
                    output.pop_last();
                }
            }
        }
        Ok(output)
    }

    fn bucket_start(&self, timestamp_micros: i64) -> i64 {
        timestamp_micros.div_euclid(self.options.history_bucket_micros)
            * self.options.history_bucket_micros
    }

    fn roll_history(&mut self, timestamp_micros: i64) {
        let next = self.bucket_start(timestamp_micros);
        let Some(active) = self.active_bucket_start else {
            self.active_bucket_start = Some(next);
            return;
        };
        if next <= active {
            return;
        }
        let bucket = DepthBucket {
            start_micros: active,
            bids: self.canonical_levels(DepthSide::Bid),
            asks: self.canonical_levels(DepthSide::Ask),
        };
        self.history_cells = self
            .history_cells
            .saturating_add(bucket.bids.len().saturating_add(bucket.asks.len()));
        self.history.push_back(bucket);
        while self.history.len() > self.options.max_history_buckets
            || self.history_cells > self.options.max_history_cells
        {
            let Some(evicted) = self.history.pop_front() else {
                break;
            };
            self.history_cells = self
                .history_cells
                .saturating_sub(evicted.bids.len().saturating_add(evicted.asks.len()));
        }
        self.active_bucket_start = Some(next);
    }

    fn public_level(&self, tick: i64, level: StoredLevel) -> DepthLevel {
        DepthLevel {
            price: tick as f64 * self.options.tick_size,
            size: level.size,
            order_count: level.order_count,
        }
    }

    fn view(&self) -> &Self {
        self.replay_projection.as_deref().unwrap_or(self)
    }

    fn canonical_levels(&self, side: DepthSide) -> Vec<DepthLevel> {
        let iter: Box<dyn Iterator<Item = (&i64, &StoredLevel)> + '_> = match side {
            DepthSide::Bid => Box::new(self.bids.iter().rev()),
            DepthSide::Ask => Box::new(self.asks.iter()),
        };
        iter.map(|(&tick, &level)| self.public_level(tick, level))
            .collect()
    }

    fn canonical_snapshot(&self) -> DepthSnapshot {
        DepthSnapshot {
            timestamp_micros: self.last_timestamp_micros.unwrap_or_default(),
            sequence: self.last_sequence.unwrap_or_default(),
            bids: self.canonical_levels(DepthSide::Bid),
            asks: self.canonical_levels(DepthSide::Ask),
        }
    }

    fn visible_event_count(&self, clock_micros: Option<i64>) -> usize {
        clock_micros.map_or(self.tape.len(), |clock| {
            self.tape
                .partition_point(|event| event.timestamp_micros() <= clock)
        })
    }

    fn refresh_replay_projection(&mut self) -> Result<DepthReplayStats, DepthError> {
        let Some(clock) = self.replay_clock_micros else {
            self.replay_projection = None;
            return Ok(DepthReplayStats {
                visible_events: self.tape.len(),
                ..DepthReplayStats::default()
            });
        };
        let visible_events = self.visible_event_count(Some(clock));
        let mut projection = Self::new(self.options)?;
        let checkpoint = self
            .replay_checkpoints
            .iter()
            .rev()
            .find(|checkpoint| checkpoint.event_count <= visible_events);
        let start = if let Some(checkpoint) = checkpoint {
            projection.set_snapshot_inner(checkpoint.snapshot.clone(), false)?;
            checkpoint.event_count
        } else {
            0
        };
        for event in &self.tape[start..visible_events] {
            match event {
                DepthTapeEvent::Snapshot(snapshot) => {
                    projection.set_snapshot_inner(snapshot.clone(), false)?;
                }
                DepthTapeEvent::Update(update) => {
                    projection.apply_update_inner(*update, false, false)?;
                }
            }
        }
        self.replay_projection = Some(Box::new(projection));
        Ok(DepthReplayStats {
            visible_events,
            rebuilt_events: visible_events.saturating_sub(start),
            checkpoint_event_count: start,
        })
    }
}

fn validate_timestamp(timestamp_micros: i64, index: usize) -> Result<(), DepthError> {
    // Same inclusive calendar boundary used by the chart's canonical timestamp validator.
    const MIN: i64 = -62_167_219_200_000_000;
    const MAX: i64 = 253_402_300_799_999_999;
    if (MIN..=MAX).contains(&timestamp_micros) {
        Ok(())
    } else {
        Err(DepthError::InvalidTimestamp { index })
    }
}

fn validate_level(
    tick_size: f64,
    level: DepthLevel,
    index: usize,
    allow_delete: bool,
) -> Result<i64, DepthError> {
    let tick = price_tick(tick_size, level.price).map_err(|error| match error {
        PriceError::Invalid => DepthError::InvalidPrice { index },
        PriceError::OffGrid => DepthError::OffGridPrice { index },
    })?;
    if !level.size.is_finite() || level.size < 0.0 || (!allow_delete && level.size == 0.0) {
        return Err(DepthError::InvalidSize { index });
    }
    if level.size == 0.0 && level.order_count.is_some_and(|count| count != 0)
        || level.size > 0.0 && level.order_count == Some(0)
    {
        return Err(DepthError::InvalidOrderCount { index });
    }
    Ok(tick)
}

fn validate_event(
    tick_size: f64,
    event: &DepthMicrostructureEvent,
    index: usize,
) -> Result<(), DepthError> {
    validate_timestamp(event.timestamp_micros, index)?;
    price_tick(tick_size, event.price).map_err(|error| match error {
        PriceError::Invalid => DepthError::InvalidPrice { index },
        PriceError::OffGrid => DepthError::OffGridPrice { index },
    })?;
    if !event.size.is_finite() || event.size <= 0.0 {
        return Err(DepthError::InvalidSize { index });
    }
    if event
        .host_label
        .as_ref()
        .is_some_and(|label| label.len() > MAX_DEPTH_EVENT_LABEL_BYTES)
    {
        return Err(DepthError::InvalidOptions);
    }
    Ok(())
}

enum PriceError {
    Invalid,
    OffGrid,
}

fn price_tick(tick_size: f64, price: f64) -> Result<i64, PriceError> {
    if !price.is_finite() {
        return Err(PriceError::Invalid);
    }
    let scaled = price / tick_size;
    if !scaled.is_finite() || scaled < i64::MIN as f64 || scaled > i64::MAX as f64 {
        return Err(PriceError::Invalid);
    }
    let rounded = scaled.round();
    if (scaled - rounded).abs() > 1e-9_f64.max(scaled.abs() * 1e-12) {
        return Err(PriceError::OffGrid);
    }
    Ok(rounded as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level(price: f64, size: f64, order_count: Option<u32>) -> DepthLevel {
        DepthLevel {
            price,
            size,
            order_count,
        }
    }

    fn snapshot(sequence: u64) -> DepthSnapshot {
        DepthSnapshot {
            timestamp_micros: 1_000_000,
            sequence,
            bids: vec![level(99.75, 10.0, Some(2)), level(99.5, 20.0, None)],
            asks: vec![level(100.0, 8.0, Some(1)), level(100.25, 12.0, None)],
        }
    }

    #[test]
    fn snapshot_queries_preserve_fixed_tick_identity_and_optional_counts() {
        let mut book = DepthBook::new(DepthOptions::default()).unwrap();
        book.set_snapshot(snapshot(10)).unwrap();
        assert_eq!(book.best_bid(), Some(level(99.75, 10.0, Some(2))));
        assert_eq!(book.best_ask(), Some(level(100.0, 8.0, Some(1))));
        assert_eq!(book.size_at_price(DepthSide::Bid, 99.5), Some(20.0));
        assert_eq!(book.cumulative_depth(DepthSide::Bid, 2), 30.0);
        assert_eq!(book.imbalance(1), Some(2.0 / 18.0));
    }

    #[test]
    fn gaps_are_typed_and_fence_mutation_until_a_new_snapshot() {
        let mut book = DepthBook::new(DepthOptions::default()).unwrap();
        book.set_snapshot(snapshot(10)).unwrap();
        let gap = DepthUpdate {
            timestamp_micros: 1_100_000,
            sequence: 13,
            previous_sequence: 12,
            side: DepthSide::Bid,
            level: level(99.75, 50.0, Some(5)),
        };
        let request = DepthResyncRequest {
            expected_previous_sequence: 10,
            received_previous_sequence: 12,
            received_sequence: 13,
        };
        assert_eq!(
            book.apply_update(gap),
            Err(DepthError::SequenceGap(request))
        );
        assert_eq!(book.best_bid().unwrap().size, 10.0);
        assert_eq!(
            book.apply_update(gap),
            Err(DepthError::ResyncRequired(request))
        );
        book.set_snapshot(snapshot(20)).unwrap();
        assert_eq!(book.pending_resync(), None);
    }

    #[test]
    fn batches_are_atomic_and_history_is_bounded_by_time_bucket() {
        let options = DepthOptions {
            max_history_buckets: 2,
            ..DepthOptions::default()
        };
        let mut book = DepthBook::new(options).unwrap();
        book.set_snapshot(snapshot(1)).unwrap();
        let updates = [
            DepthUpdate {
                timestamp_micros: 1_100_000,
                sequence: 2,
                previous_sequence: 1,
                side: DepthSide::Bid,
                level: level(99.75, 11.0, Some(2)),
            },
            DepthUpdate {
                timestamp_micros: 1_200_000,
                sequence: 3,
                previous_sequence: 2,
                side: DepthSide::Ask,
                level: level(100.0, 0.0, Some(4)),
            },
        ];
        assert!(book.apply_updates(&updates).is_err());
        assert_eq!(book.last_sequence(), Some(1));
        for sequence in 2..=5 {
            book.apply_update(DepthUpdate {
                timestamp_micros: sequence as i64 * 100_000 + 1_000_000,
                sequence,
                previous_sequence: sequence - 1,
                side: DepthSide::Bid,
                level: level(99.75, sequence as f64, Some(1)),
            })
            .unwrap();
        }
        assert_eq!(book.history().len(), 2);
    }

    #[test]
    fn malformed_or_crossed_snapshots_are_atomic() {
        let mut book = DepthBook::new(DepthOptions::default()).unwrap();
        book.set_snapshot(snapshot(10)).unwrap();
        let before = book.best_bid();
        let mut crossed = snapshot(11);
        crossed.bids[0].price = 100.0;
        assert_eq!(book.set_snapshot(crossed), Err(DepthError::CrossedSnapshot));
        assert_eq!(book.best_bid(), before);
        let mut off_grid = snapshot(11);
        off_grid.asks[0].price = 100.1;
        assert_eq!(
            book.set_snapshot(off_grid),
            Err(DepthError::OffGridPrice { index: 0 })
        );
        assert_eq!(book.best_bid(), before);
    }

    #[test]
    fn chart_owns_one_book_per_key_and_rejects_option_drift() {
        let mut chart = crate::ChartEngine::new(600.0, 400.0, 1.0);
        let id = chart
            .add_depth_stream("CME:CL", DepthOptions::default())
            .unwrap();
        assert_eq!(chart.depth_stream_id("CME:CL"), Some(id));
        assert_eq!(
            chart.add_depth_stream("CME:CL", DepthOptions::default()),
            Ok(id)
        );
        let changed = DepthOptions {
            tick_size: 0.01,
            ..DepthOptions::default()
        };
        assert_eq!(
            chart.add_depth_stream("CME:CL", changed),
            Err(DepthError::InvalidOptions)
        );
        let mut negative = snapshot(1);
        negative.bids = vec![level(-1.25, 10.0, None)];
        negative.asks = vec![level(-1.0, 12.0, None)];
        chart.set_depth_snapshot(id, negative).unwrap();
        assert_eq!(
            chart.depth_book(id).unwrap().best_bid().unwrap().price,
            -1.25
        );
        assert!(chart.remove_depth_stream(id));
        assert_eq!(chart.depth_stream_id("CME:CL"), None);
    }

    #[test]
    fn level_cap_retains_nearest_prices_without_breaking_sequence_continuity() {
        let mut book = DepthBook::new(DepthOptions {
            max_levels_per_side: 2,
            ..DepthOptions::default()
        })
        .unwrap();
        book.set_snapshot(DepthSnapshot {
            timestamp_micros: 1_000_000,
            sequence: 1,
            bids: vec![
                level(99.0, 1.0, None),
                level(99.5, 1.0, None),
                level(99.75, 1.0, None),
            ],
            asks: vec![
                level(100.0, 1.0, None),
                level(100.25, 1.0, None),
                level(101.0, 1.0, None),
            ],
        })
        .unwrap();
        assert_eq!(
            book.levels(DepthSide::Bid)
                .iter()
                .map(|level| level.price)
                .collect::<Vec<_>>(),
            vec![99.75, 99.5]
        );
        assert_eq!(
            book.levels(DepthSide::Ask)
                .iter()
                .map(|level| level.price)
                .collect::<Vec<_>>(),
            vec![100.0, 100.25]
        );
        book.apply_update(DepthUpdate {
            timestamp_micros: 1_100_000,
            sequence: 2,
            previous_sequence: 1,
            side: DepthSide::Bid,
            level: level(100.0, 2.0, None),
        })
        .unwrap();
        assert_eq!(book.last_sequence(), Some(2));
        assert_eq!(book.best_bid().unwrap().price, 100.0);
        assert_eq!(book.levels(DepthSide::Bid).len(), 2);
    }

    #[test]
    fn ladder_and_studies_filter_without_duplicating_book_state() {
        let mut book = DepthBook::new(DepthOptions::default()).unwrap();
        book.set_snapshot(snapshot(10)).unwrap();
        let ladder = book.ladder(2, 9.0, Some(1));
        assert_eq!(
            ladder.iter().map(|row| row.price).collect::<Vec<_>>(),
            vec![100.25, 99.75, 99.5]
        );
        let study = book.study_snapshot(2, 0.0, None);
        assert_eq!(
            study
                .bid_cumulative
                .iter()
                .map(|level| (level.price, level.size))
                .collect::<Vec<_>>(),
            vec![(99.75, 10.0), (99.5, 30.0)]
        );
        assert_eq!(
            study
                .ask_cumulative
                .iter()
                .map(|level| (level.price, level.size))
                .collect::<Vec<_>>(),
            vec![(100.0, 8.0), (100.25, 20.0)]
        );
        assert_eq!(study.imbalance, Some(0.2));
    }

    #[test]
    fn host_detected_microstructure_events_are_capped_and_collapse_for_lod() {
        let options = DepthOptions {
            max_event_markers: 3,
            ..DepthOptions::default()
        };
        let mut book = DepthBook::new(options).unwrap();
        for index in 0..4 {
            book.push_microstructure_event(DepthMicrostructureEvent {
                timestamp_micros: 1_000_000 + index * 1_000,
                price: 100.0 + index as f64 * 0.25,
                size: 10.0,
                side: Some(DepthSide::Ask),
                kind: if index == 3 {
                    DepthEventKind::Sweep
                } else {
                    DepthEventKind::PulledLiquidity
                },
                host_label: Some(format!("event {index}")),
            })
            .unwrap();
        }
        let collapsed = book.microstructure_events_lod(0, 2_000_000, 1);
        assert_eq!(collapsed.len(), 1);
        assert_eq!(collapsed[0].event_count, 3);
        assert_eq!(collapsed[0].kind, DepthEventKind::Mixed);
        assert_eq!(collapsed[0].host_label, None);
        assert_eq!(
            book.push_microstructure_event(DepthMicrostructureEvent {
                timestamp_micros: 2_000_001,
                price: 100.0,
                size: 1.0,
                side: None,
                kind: DepthEventKind::SizeCluster,
                host_label: Some("x".repeat(MAX_DEPTH_EVENT_LABEL_BYTES + 1)),
            }),
            Err(DepthError::InvalidOptions)
        );
    }

    #[test]
    fn replay_masks_future_depth_without_blocking_canonical_ingest() {
        let mut book = DepthBook::new(DepthOptions::default()).unwrap();
        book.set_snapshot(snapshot(1)).unwrap();
        for sequence in 2..=3 {
            book.apply_update(DepthUpdate {
                timestamp_micros: sequence as i64 * 1_000_000,
                sequence,
                previous_sequence: sequence - 1,
                side: DepthSide::Bid,
                level: level(99.75, sequence as f64 * 10.0, Some(2)),
            })
            .unwrap();
        }
        book.set_replay_clock_micros(Some(2_500_000)).unwrap();
        assert_eq!(book.last_sequence(), Some(2));
        assert_eq!(book.best_bid().unwrap().size, 20.0);
        book.apply_update(DepthUpdate {
            timestamp_micros: 4_000_000,
            sequence: 4,
            previous_sequence: 3,
            side: DepthSide::Bid,
            level: level(99.75, 40.0, Some(2)),
        })
        .unwrap();
        assert_eq!(book.last_sequence(), Some(2));
        book.set_replay_clock_micros(Some(4_000_000)).unwrap();
        assert_eq!(book.last_sequence(), Some(4));
        assert_eq!(book.best_bid().unwrap().size, 40.0);
        book.set_replay_clock_micros(None).unwrap();
        assert_eq!(book.last_sequence(), Some(4));
    }

    #[test]
    fn backward_depth_replay_restores_a_bounded_checkpoint_suffix() {
        let mut book = DepthBook::new(DepthOptions::default()).unwrap();
        book.set_snapshot(snapshot(1)).unwrap();
        for sequence in 2..=2_100 {
            book.apply_update(DepthUpdate {
                timestamp_micros: 1_000_000 + sequence as i64 * 1_000,
                sequence,
                previous_sequence: sequence - 1,
                side: DepthSide::Bid,
                level: level(99.75, sequence as f64, Some(1)),
            })
            .unwrap();
        }
        let stats = book.set_replay_clock_micros(Some(3_050_000)).unwrap();
        assert_eq!(stats.visible_events, 2_050);
        assert_eq!(stats.checkpoint_event_count, 2_048);
        assert_eq!(stats.rebuilt_events, 2);
        assert_eq!(book.last_sequence(), Some(2_050));
        assert_eq!(book.best_bid().unwrap().size, 2_050.0);
    }

    #[test]
    fn heatmap_keeps_finalized_chunks_and_replaces_only_the_live_edge_image() {
        let mut chart = crate::ChartEngine::new(600.0, 400.0, 1.0);
        chart
            .set_series_data(
                0,
                &[1.0, 2.0, 3.0],
                &[100.0; 3],
                &[101.0; 3],
                &[99.0; 3],
                &[100.0; 3],
            )
            .unwrap();
        chart.time_scale.set_width(600.0);
        chart.layout_panes(372.0);
        chart.fit_content();
        chart.set_visible_logical_range(-1.0, 3.0);
        chart.autoscale_visible();
        let stream = chart
            .add_depth_stream("heatmap", DepthOptions::default())
            .unwrap();
        chart.set_depth_snapshot(stream, snapshot(1)).unwrap();
        let heatmap = chart
            .add_depth_heatmap(
                stream,
                DepthHeatmapOptions {
                    price_min: 99.0,
                    price_max: 101.0,
                    maximum_size: 100.0,
                    ..DepthHeatmapOptions::default()
                },
            )
            .unwrap();
        chart
            .set_depth_microstructure_events(
                stream,
                vec![DepthMicrostructureEvent {
                    timestamp_micros: 1_125_000,
                    price: 100.0,
                    size: 20.0,
                    side: Some(DepthSide::Ask),
                    kind: DepthEventKind::Sweep,
                    host_label: Some("ask sweep".to_string()),
                }],
            )
            .unwrap();
        let event_layer = chart
            .add_depth_event_layer(stream, DepthEventLayerOptions::default())
            .unwrap();
        assert_eq!(chart.depth_heatmaps[&heatmap].chunks.len(), 0);
        assert!(chart.depth_heatmaps[&heatmap].active.is_some());
        chart
            .update_depth(
                stream,
                DepthUpdate {
                    timestamp_micros: 1_100_000,
                    sequence: 2,
                    previous_sequence: 1,
                    side: DepthSide::Bid,
                    level: level(99.75, 20.0, Some(2)),
                },
            )
            .unwrap();
        assert_eq!(chart.depth_heatmaps[&heatmap].chunks.len(), 1);
        assert!(chart.depth_heatmaps[&heatmap].active.is_some());
        chart.build_frame();
        assert!(chart.depth_time_coordinate(1_000_000).is_some());
        assert!(chart.series_price_to_coordinate(0, 99.0).is_some());
        let mut direct = Vec::new();
        chart.build_depth_heatmap_frame(0, 1.0, 1.0, &mut direct);
        assert_eq!(direct.len(), 2);
        let frame = chart.build_frame();
        let keys = frame.panes[0]
            .under
            .iter()
            .filter_map(|primitive| match primitive {
                aeris_charts_render::draw_list::Prim::Image { image, .. } => Some(image.key),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(keys.len(), 2);
        chart
            .update_depth(
                stream,
                DepthUpdate {
                    timestamp_micros: 1_150_000,
                    sequence: 3,
                    previous_sequence: 2,
                    side: DepthSide::Ask,
                    level: level(100.0, 30.0, Some(3)),
                },
            )
            .unwrap();
        chart.build_frame();
        let frame = chart.build_frame();
        let next_keys = frame.panes[0]
            .under
            .iter()
            .filter_map(|primitive| match primitive {
                aeris_charts_render::draw_list::Prim::Image { image, .. } => Some(image.key),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(next_keys.len(), 2);
        assert_eq!(next_keys[0], keys[0]);
        assert_ne!(next_keys[1], keys[1]);
        assert!(frame.panes[0].top_prims.iter().any(|primitive| matches!(
            primitive,
            aeris_charts_render::draw_list::Prim::Circle { .. }
        )));
        assert!(chart.remove_depth_event_layer(event_layer));
    }

    /// A chart with one-minute bars at `bar_times` (seconds) and a heatmap fed one snapshot per
    /// `snapshot_times` entry, every visible bar in view at one CSS px per device px.
    fn heatmap_chart(
        bar_times: &[f64],
        snapshot_times: &[i64],
        bucket_micros: i64,
    ) -> crate::ChartEngine {
        let mut chart = crate::ChartEngine::new(600.0, 400.0, 1.0);
        let count = bar_times.len();
        chart
            .set_series_data(
                0,
                bar_times,
                &vec![100.0; count],
                &vec![101.0; count],
                &vec![99.0; count],
                &vec![100.0; count],
            )
            .unwrap();
        chart.time_scale.set_width(600.0);
        chart.layout_panes(372.0);
        chart.set_visible_logical_range(-1.0, count as f64);
        chart.autoscale_visible();
        let stream = chart
            .add_depth_stream(
                "slots",
                DepthOptions {
                    history_bucket_micros: bucket_micros,
                    ..DepthOptions::default()
                },
            )
            .unwrap();
        for (index, &time) in snapshot_times.iter().enumerate() {
            chart
                .set_depth_snapshot(
                    stream,
                    DepthSnapshot {
                        timestamp_micros: time * 1_000_000,
                        sequence: index as u64 + 1,
                        bids: vec![level(99.75, 500.0, None)],
                        asks: vec![level(100.25, 500.0, None)],
                    },
                )
                .unwrap();
        }
        chart
            .add_depth_heatmap(
                stream,
                DepthHeatmapOptions {
                    price_min: 99.0,
                    price_max: 101.0,
                    ..DepthHeatmapOptions::default()
                },
            )
            .unwrap();
        chart
    }

    /// `(source, rect, sampling)` of every heatmap image, in paint order.
    fn heatmap_images(
        chart: &mut crate::ChartEngine,
    ) -> Vec<(
        [f32; 4],
        [f32; 4],
        aeris_charts_render::draw_list::ImageSampling,
    )> {
        chart.build_frame().panes[0]
            .under
            .iter()
            .filter_map(|prim| match prim {
                aeris_charts_render::draw_list::Prim::Image {
                    source,
                    rect,
                    sampling,
                    ..
                } => Some((*source, *rect, *sampling)),
                _ => None,
            })
            .collect()
    }

    fn bar_edges(chart: &crate::ChartEngine, index: i64) -> (f32, f32) {
        let center = chart.time_scale.index_to_coordinate(index);
        let half = chart.time_scale.bar_spacing() / 2.0;
        ((center - half) as f32, (center + half) as f32)
    }

    fn assert_close(actual: f32, expected: f32, what: &str) {
        assert!(
            (actual - expected).abs() < 1e-3,
            "{what}: {actual} != {expected}"
        );
    }

    #[test]
    fn heatmap_columns_fill_their_bar_slots_from_the_first_to_the_latest_bar() {
        // Ten one-minute bars from 600 s; book snapshots start two minutes before the first
        // bar and end one minute after the last bar's slot.
        let bars: Vec<f64> = (0..10).map(|i| 600.0 + 60.0 * f64::from(i)).collect();
        let snapshots: Vec<i64> = (0..13).map(|i| 480 + 60 * i).collect();
        let mut chart = heatmap_chart(&bars, &snapshots, 60_000_000);
        let images = heatmap_images(&mut chart);
        // The chunk's completed buckets (480..1200) draw only where bars exist; the live 1200
        // bucket lies past the last bar's slot and is clipped, not squeezed onto it.
        assert_eq!(images.len(), 1, "{images:?}");
        let (source, rect, sampling) = images[0];
        assert_eq!(
            sampling,
            aeris_charts_render::draw_list::ImageSampling::Nearest
        );
        // Chunk columns start at 0 s, so bar 0 (600 s) is column 10 and bar 9 is column 19.
        assert_eq!(source[0], 10.0);
        assert_eq!(source[2], 10.0);
        let (first_left, _) = bar_edges(&chart, 0);
        let (_, last_right) = bar_edges(&chart, 9);
        assert_close(rect[0], first_left, "first bar's left edge");
        assert_close(rect[0] + rect[2], last_right, "latest bar's right edge");
        // Rows span half a tick beyond the first and last tick prices.
        let top = chart.series_price_to_coordinate(0, 101.125).unwrap() as f32;
        let bottom = chart.series_price_to_coordinate(0, 98.875).unwrap() as f32;
        assert_close(rect[1], top, "top row edge");
        assert_close(rect[1] + rect[3], bottom, "bottom row edge");
    }

    #[test]
    fn live_heatmap_column_covers_the_latest_bar_slot() {
        let bars: Vec<f64> = (0..5).map(|i| 600.0 + 60.0 * f64::from(i)).collect();
        let snapshots: Vec<i64> = (0..5).map(|i| 600 + 60 * i).collect();
        let mut chart = heatmap_chart(&bars, &snapshots, 60_000_000);
        let images = heatmap_images(&mut chart);
        assert_eq!(images.len(), 2, "{images:?}");
        let (live_source, live_rect, _) = images[1];
        assert_eq!(live_source, [0.0, 0.0, 1.0, 9.0]);
        let (left, right) = bar_edges(&chart, 4);
        assert_close(live_rect[0], left, "live column left edge");
        assert_close(live_rect[0] + live_rect[2], right, "live column right edge");
        let (_, history_rect, _) = images[0];
        assert_close(
            history_rect[0] + history_rect[2],
            left,
            "history meets the live column",
        );
    }

    #[test]
    fn heatmap_session_gaps_split_columns_at_the_bar_boundary() {
        // Two sessions of five bars with an 11-minute break; the book keeps updating through it.
        let bars: Vec<f64> = (0..5)
            .map(|i| 600.0 + 60.0 * f64::from(i))
            .chain((0..5).map(|i| 1_500.0 + 60.0 * f64::from(i)))
            .collect();
        // The last snapshot (1800 s) opens a live bucket past bar 9's slot, which is clipped.
        let snapshots: Vec<i64> = (0..21).map(|i| 600 + 60 * i).collect();
        let mut chart = heatmap_chart(&bars, &snapshots, 60_000_000);
        let images = heatmap_images(&mut chart);
        assert_eq!(images.len(), 2, "{images:?}");
        // First session: columns 10..15. Break buckets 900..1500 have no bar and are skipped.
        assert_eq!((images[0].0[0], images[0].0[2]), (10.0, 5.0));
        assert_close(images[0].1[0], bar_edges(&chart, 0).0, "session one start");
        assert_close(
            images[0].1[0] + images[0].1[2],
            bar_edges(&chart, 4).1,
            "session one end",
        );
        // The second session resumes at column 25 directly beside bar 4 on screen.
        assert_eq!((images[1].0[0], images[1].0[2]), (25.0, 5.0));
        assert_close(images[1].1[0], bar_edges(&chart, 5).0, "session two start");
        assert_close(
            images[1].1[0] + images[1].1[2],
            bar_edges(&chart, 9).1,
            "session two end",
        );
    }

    #[test]
    fn heatmap_buckets_shorter_than_bars_subdivide_their_bar_in_time() {
        // Three one-minute bars, fifteen-second buckets: four columns per bar.
        let bars = [600.0, 660.0, 720.0];
        let snapshots: Vec<i64> = (0..12).map(|i| 600 + 15 * i).collect();
        let mut chart = heatmap_chart(&bars, &snapshots, 15_000_000);
        let images = heatmap_images(&mut chart);
        assert_eq!(images.len(), 2, "{images:?}");
        let spacing = chart.time_scale.bar_spacing() as f32;
        let (history_source, history_rect, _) = images[0];
        // Chunk span 480 s from 480 s: 600 s is column 8; eleven completed buckets.
        assert_eq!((history_source[0], history_source[2]), (8.0, 11.0));
        assert_close(history_rect[2], spacing * 11.0 / 4.0, "eleven quarter bars");
        let (_, live_rect, _) = images[1];
        assert_close(
            live_rect[2],
            spacing / 4.0,
            "the live bucket is a quarter bar",
        );
        assert_close(
            live_rect[0] + live_rect[2],
            bar_edges(&chart, 2).1,
            "the live bucket ends the latest bar",
        );
    }
    fn profile_chart() -> (crate::ChartEngine, u64) {
        let mut chart = crate::ChartEngine::new(600.0, 400.0, 1.0);
        chart
            .set_series_data(
                0,
                &[1.0, 2.0, 3.0],
                &[100.0; 3],
                &[101.0; 3],
                &[99.0; 3],
                &[100.0; 3],
            )
            .unwrap();
        chart.time_scale.set_width(600.0);
        chart.layout_panes(372.0);
        chart.fit_content();
        chart.set_visible_logical_range(-1.0, 3.0);
        chart.autoscale_visible();
        let stream = chart
            .add_depth_stream("profile", DepthOptions::default())
            .unwrap();
        chart.set_depth_snapshot(stream, snapshot(1)).unwrap();
        (chart, stream)
    }

    /// Depth bar fills as `(x, w, y, opaque hue)`: flat and edge-faded fills both count, and the
    /// hue ignores the fill opacity and fade so tests can match a side by its color.
    fn profile_rects(prims: &[aeris_charts_render::draw_list::Prim]) -> Vec<(i32, i32, i32, u32)> {
        use aeris_charts_render::color::Color;
        use aeris_charts_render::draw_list::Prim;
        let hue = |color: Color| Color::rgb(color.r(), color.g(), color.b()).0;
        prims
            .iter()
            .filter_map(|primitive| match primitive {
                Prim::Rect { rect, color } => Some((rect.x, rect.w, rect.y, hue(*color))),
                Prim::GradientRect { rect, gradient } => {
                    Some((rect.x, rect.w, rect.y, hue(gradient.top)))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn depth_profile_validates_options_and_follows_its_stream() {
        let (mut chart, stream) = profile_chart();
        let invalid = [
            DepthProfileOptions {
                pane_index: 1,
                ..DepthProfileOptions::default()
            },
            DepthProfileOptions {
                levels_per_side: 0,
                ..DepthProfileOptions::default()
            },
            DepthProfileOptions {
                levels_per_side: MAX_DEPTH_PROFILE_LEVELS_PER_SIDE + 1,
                ..DepthProfileOptions::default()
            },
            DepthProfileOptions {
                max_width: f64::NAN,
                ..DepthProfileOptions::default()
            },
            DepthProfileOptions {
                max_width: 0.0,
                ..DepthProfileOptions::default()
            },
            DepthProfileOptions {
                opacity: 1.5,
                ..DepthProfileOptions::default()
            },
        ];
        let restyled = chart
            .add_depth_profile(stream, DepthProfileOptions::default())
            .unwrap();
        for options in invalid {
            assert_eq!(
                chart.add_depth_profile(stream, options),
                Err(DepthError::InvalidOptions)
            );
            assert_eq!(
                chart.set_depth_profile_options(restyled, options),
                Err(DepthError::InvalidOptions)
            );
        }
        let wider = DepthProfileOptions {
            levels_per_side: 10,
            max_width: 200.0,
            opacity: 0.8,
            show_sizes: false,
            bid_rgba: Some([1, 2, 3, 255]),
            ..DepthProfileOptions::default()
        };
        chart.set_depth_profile_options(restyled, wider).unwrap();
        assert_eq!(chart.depth_profiles[&restyled].options, wider);
        assert_eq!(chart.depth_profiles[&restyled].stream_id, stream);
        assert_eq!(
            chart.set_depth_profile_options(restyled + 99, wider),
            Err(DepthError::InvalidOptions)
        );
        assert!(chart.remove_depth_profile(restyled));
        assert_eq!(
            chart.add_depth_profile(stream + 1, DepthProfileOptions::default()),
            Err(DepthError::InvalidOptions)
        );
        for _ in 0..MAX_DEPTH_PROFILES {
            chart
                .add_depth_profile(stream, DepthProfileOptions::default())
                .unwrap();
        }
        assert_eq!(
            chart.add_depth_profile(stream, DepthProfileOptions::default()),
            Err(DepthError::InvalidOptions)
        );
        assert!(chart.remove_depth_stream(stream));
        assert!(chart.depth_profiles.is_empty());
    }

    #[test]
    fn depth_profiles_hide_title_chips_only_on_their_pane_until_removed() {
        let (mut chart, stream) = profile_chart();
        chart.series_entry_mut(0).unwrap().title = "MAIN".to_string();
        let other = chart.add_series(crate::SeriesKind::Line);
        chart
            .set_series_data(
                other,
                &[1.0, 2.0, 3.0],
                &[50.0; 3],
                &[50.0; 3],
                &[50.0; 3],
                &[50.0; 3],
            )
            .unwrap();
        chart.set_series_pane(other, 1, Some(1.0));
        chart.series_entry_mut(other).unwrap().title = "OSC".to_string();
        chart.layout_panes(372.0);
        chart.autoscale_visible();
        let titles = |chart: &mut crate::ChartEngine| {
            let mut titles = chart
                .build_axis_frame(
                    80.0,
                    |text, _| text.len() as f64 * 7.0,
                    |text, _| text.len() as f64 * 6.0,
                )
                .labels
                .into_iter()
                .map(|label| label.text)
                .filter(|text| text == "MAIN" || text == "OSC")
                .collect::<Vec<_>>();
            titles.sort();
            titles
        };
        assert_eq!(titles(&mut chart), ["MAIN", "OSC"]);

        let profile = chart
            .add_depth_profile(stream, DepthProfileOptions::default())
            .unwrap();
        assert_eq!(
            titles(&mut chart),
            ["OSC"],
            "the depth pane drops its name chips"
        );
        assert!(chart.series_entry(0).unwrap().title_visible);
        assert!(chart.remove_depth_profile(profile));
        assert_eq!(titles(&mut chart), ["MAIN", "OSC"]);

        let heatmap = chart
            .add_depth_heatmap(
                stream,
                DepthHeatmapOptions {
                    pane_index: 1,
                    price_min: 99.0,
                    price_max: 101.0,
                    maximum_size: 100.0,
                    ..DepthHeatmapOptions::default()
                },
            )
            .unwrap();
        assert_eq!(
            titles(&mut chart),
            ["MAIN", "OSC"],
            "a heatmap alone keeps the pane's name chips"
        );
        let beside = chart
            .add_depth_profile(
                stream,
                DepthProfileOptions {
                    pane_index: 1,
                    ..DepthProfileOptions::default()
                },
            )
            .unwrap();
        assert_eq!(titles(&mut chart), ["MAIN"]);
        // The profile travels with its pane, so the chip stays hidden beside it.
        assert!(chart.swap_panes(0, 1));
        assert_eq!(chart.depth_profiles[&beside].options.pane_index, 0);
        assert_eq!(chart.depth_heatmaps[&heatmap].options.pane_index, 0);
        assert_eq!(titles(&mut chart), ["MAIN"]);
        assert!(chart.remove_depth_profile(beside));
        assert_eq!(titles(&mut chart), ["MAIN", "OSC"]);
        assert!(chart.remove_depth_heatmap(heatmap));
        assert_eq!(titles(&mut chart), ["MAIN", "OSC"]);

        let restyled = chart
            .add_depth_profile(stream, DepthProfileOptions::default())
            .unwrap();
        assert_eq!(titles(&mut chart), ["MAIN"]);
        chart
            .set_depth_profile_options(
                restyled,
                DepthProfileOptions {
                    pane_index: 1,
                    ..DepthProfileOptions::default()
                },
            )
            .unwrap();
        assert_eq!(titles(&mut chart), ["OSC"]);
        assert!(chart.remove_depth_stream(stream));
        assert_eq!(titles(&mut chart), ["MAIN", "OSC"]);
    }

    #[test]
    fn depth_profile_draws_right_anchored_bars_scaled_to_the_largest_level() {
        let (mut chart, stream) = profile_chart();
        let profile = chart
            .add_depth_profile(
                stream,
                DepthProfileOptions {
                    max_width: 100.0,
                    bid_rgba: Some([0, 200, 0, 255]),
                    ask_rgba: Some([200, 0, 0, 255]),
                    opacity: 1.0,
                    show_sizes: false,
                    ..DepthProfileOptions::default()
                },
            )
            .unwrap();
        let frame = chart.build_frame();
        let right = chart.pane_w.round() as i32;
        let bid = aeris_charts_render::color::Color::rgba(0, 200, 0, 255).0;
        let ask = aeris_charts_render::color::Color::rgba(200, 0, 0, 255).0;
        let mut rects = profile_rects(&frame.panes[0].main)
            .into_iter()
            .filter(|&(_, _, _, color)| color == bid || color == ask)
            .collect::<Vec<_>>();
        rects.sort_by_key(|&(_, _, y, _)| y);
        // Asks 100.25 (12) and 100.0 (8) above bids 99.75 (10) and 99.5 (20, the largest).
        let widths = rects.iter().map(|&(_, w, _, _)| w).collect::<Vec<_>>();
        assert_eq!(widths, vec![60, 40, 50, 100]);
        let colors = rects.iter().map(|&(_, _, _, c)| c).collect::<Vec<_>>();
        assert_eq!(colors, vec![ask, ask, bid, bid]);
        assert!(rects.iter().all(|&(x, w, _, _)| x + w == right));

        chart
            .update_depth(
                stream,
                DepthUpdate {
                    timestamp_micros: 1_100_000,
                    sequence: 2,
                    previous_sequence: 1,
                    side: DepthSide::Ask,
                    level: level(100.0, 40.0, None),
                },
            )
            .unwrap();
        let frame = chart.build_frame();
        let widths = profile_rects(&frame.panes[0].main)
            .into_iter()
            .filter(|&(_, _, _, color)| color == ask)
            .map(|(_, w, _, _)| w)
            .collect::<Vec<_>>();
        assert!(
            widths.contains(&100),
            "the updated ask becomes the largest level"
        );

        assert!(chart.remove_depth_profile(profile));
        let frame = chart.build_frame();
        assert!(
            profile_rects(&frame.panes[0].main)
                .iter()
                .all(|&(_, _, _, color)| color != bid && color != ask)
        );
    }

    /// The platform order-book style: `positive` bids and order-book-negative asks filled at 0.8
    /// inside full-opacity borders, `text-primary` sizes, and each side fading to transparent
    /// over its last 28% away from the spread.
    #[test]
    fn depth_profile_defaults_follow_the_order_book_tokens() {
        use aeris_charts_core::style::{
            DARK_ORDER_BOOK_NEGATIVE_RGB, DARK_POSITIVE_RGB, DARK_TEXT_PRIMARY_RGB,
            LIGHT_ORDER_BOOK_NEGATIVE_RGB, LIGHT_POSITIVE_RGB, LIGHT_TEXT_PRIMARY_RGB,
            ORDER_BOOK_FILL_ALPHA,
        };
        use aeris_charts_render::color::Color;
        use aeris_charts_render::draw_list::{Gradient, Prim};
        let (mut chart, stream) = profile_chart();
        chart
            .add_depth_profile(stream, DepthProfileOptions::default())
            .unwrap();
        for (theme, bid, ask, ink) in [
            (
                crate::ChartTheme::Dark,
                DARK_POSITIVE_RGB,
                DARK_ORDER_BOOK_NEGATIVE_RGB,
                DARK_TEXT_PRIMARY_RGB,
            ),
            (
                crate::ChartTheme::Light,
                LIGHT_POSITIVE_RGB,
                LIGHT_ORDER_BOOK_NEGATIVE_RGB,
                LIGHT_TEXT_PRIMARY_RGB,
            ),
        ] {
            chart.set_theme(theme);
            let mut direct = Vec::new();
            chart.build_depth_profile_frame(0, 600, 1.0, 1.0, &mut direct);
            let at = |(r, g, b): (u8, u8, u8), alpha| Color::rgba(r, g, b, alpha);
            let fill = ORDER_BOOK_FILL_ALPHA;
            // The two levels nearest the spread are flat 0.8 fills.
            let flats = direct
                .iter()
                .filter_map(|primitive| match primitive {
                    Prim::Rect { color, .. } => Some(*color),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(flats, vec![at(ask, fill), at(bid, fill)], "{theme:?} fills");
            // The far levels fade out: asks toward the top, bids toward the bottom.
            let fades = direct
                .iter()
                .filter_map(|primitive| match primitive {
                    Prim::GradientRect { gradient, .. } => Some(*gradient),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(fades.len(), 2, "{theme:?} faded levels");
            assert_eq!(fades[0].top, at(ask, 0));
            assert_eq!(fades[1].bottom, at(bid, 0));
            let Gradient { bottom, .. } = fades[0];
            assert!(bottom.a() > 0 && bottom.a() <= fill);
            // Borders stay at full opacity where the side does not fade.
            let frames = direct
                .iter()
                .filter_map(|primitive| match primitive {
                    Prim::RectFrame { color, border, .. } => Some((*color, *border)),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(frames.len(), 4);
            assert_eq!(frames[1], (at(ask, 0xff), 1));
            assert_eq!(frames[2], (at(bid, 0xff), 1));
            let texts = direct
                .iter()
                .filter_map(|primitive| match primitive {
                    Prim::Text { color, .. } => Some(*color),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(texts.len(), 4);
            assert!(
                texts
                    .iter()
                    .all(|&color| (color.r(), color.g(), color.b()) == ink),
                "{theme:?} sizes print in text-primary"
            );
            assert_eq!(texts[1].a(), 0xff);
            assert!(texts[0].a() < 0xff, "far sizes fade with their side");
        }
    }

    #[test]
    fn depth_profile_prints_sizes_only_when_rows_fit_the_text() {
        let (mut chart, stream) = profile_chart();
        chart
            .add_depth_profile(stream, DepthProfileOptions::default())
            .unwrap();
        let mut direct = Vec::new();
        chart.build_depth_profile_frame(0, 600, 1.0, 1.0, &mut direct);
        let texts = direct
            .iter()
            .filter_map(|primitive| match primitive {
                aeris_charts_render::draw_list::Prim::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let rect_count = profile_rects(&direct).len();
        assert_eq!(rect_count, 4);
        // A four-tick book autoscaled into the pane leaves rows tall enough for every size.
        assert_eq!(texts, vec!["12", "8", "10", "20"]);
    }

    #[test]
    fn depth_profile_merges_ticks_too_short_to_read_into_round_rows() {
        let mut chart = crate::ChartEngine::new(600.0, 400.0, 1.0);
        chart
            .set_series_data(
                0,
                &[1.0, 2.0, 3.0],
                &[100.0; 3],
                &[150.0; 3],
                &[50.0; 3],
                &[100.0; 3],
            )
            .unwrap();
        chart.time_scale.set_width(600.0);
        chart.layout_panes(372.0);
        chart.fit_content();
        chart.set_visible_logical_range(-1.0, 3.0);
        chart.autoscale_visible();
        let stream = chart
            .add_depth_stream("profile", DepthOptions::default())
            .unwrap();
        chart.set_depth_snapshot(stream, snapshot(1)).unwrap();
        chart
            .add_depth_profile(
                stream,
                DepthProfileOptions {
                    max_width: 100.0,
                    bid_rgba: Some([0, 200, 0, 255]),
                    ask_rgba: Some([200, 0, 0, 255]),
                    opacity: 1.0,
                    ..DepthProfileOptions::default()
                },
            )
            .unwrap();
        let mut direct = Vec::new();
        chart.build_depth_profile_frame(0, 600, 1.0, 1.0, &mut direct);
        let bid = aeris_charts_render::color::Color::rgba(0, 200, 0, 255).0;
        let ask = aeris_charts_render::color::Color::rgba(200, 0, 0, 255).0;
        let mut rects = profile_rects(&direct)
            .into_iter()
            .map(|(_, w, y, color)| (y, w, color))
            .collect::<Vec<_>>();
        rects.sort_by_key(|&(y, _, _)| y);
        // A quarter tick is under a pixel here, so twenty-tick ($5) rows hold each side:
        // asks 100.0 + 100.25 = 20 and bids 99.75 + 99.5 = 30, the largest.
        let summary = rects
            .iter()
            .map(|&(_, w, color)| (w, color))
            .collect::<Vec<_>>();
        assert_eq!(summary, vec![(67, ask), (100, bid)]);
        // Each merged row is tall enough to print its summed size.
        let texts = direct
            .iter()
            .filter_map(|primitive| match primitive {
                aeris_charts_render::draw_list::Prim::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(texts, vec!["20", "30"]);
    }

    #[test]
    fn depth_profile_merges_full_book_before_applying_levels_per_side() {
        // Mirrors BTCUSDT.P ($0.10 tick, 1,000 raw levels/side spanning ±$100) on a normal
        // $880 visible chart (58,280..59,160) with default levels_per_side = 200.
        let mut chart = crate::ChartEngine::new(900.0, 580.0, 1.0);
        chart
            .set_series_data(
                0,
                &[1.0, 2.0, 3.0],
                &[58_850.0; 3],
                &[59_160.0; 3],
                &[58_280.0; 3],
                &[58_850.0; 3],
            )
            .unwrap();
        chart.time_scale.set_width(900.0);
        chart.layout_panes(550.0);
        chart.fit_content();
        chart.set_visible_logical_range(-1.0, 3.0);
        chart.autoscale_visible();

        let stream = chart
            .add_depth_stream(
                "btc_agg",
                DepthOptions {
                    tick_size: 0.1,
                    max_levels_per_side: 2_000,
                    ..DepthOptions::default()
                },
            )
            .unwrap();
        let bids = (0..1_000)
            .map(|i| level(58_849.9 - i as f64 * 0.1, 1.0, None))
            .collect::<Vec<_>>();
        let asks = (0..1_000)
            .map(|i| level(58_850.0 + i as f64 * 0.1, 1.0, None))
            .collect::<Vec<_>>();
        chart
            .set_depth_snapshot(
                stream,
                DepthSnapshot {
                    timestamp_micros: 1_000_000,
                    sequence: 1,
                    bids,
                    asks,
                },
            )
            .unwrap();
        chart
            .add_depth_profile(
                stream,
                DepthProfileOptions {
                    levels_per_side: 200,
                    max_width: 120.0,
                    bid_rgba: Some([0, 180, 220, 255]),
                    ask_rgba: Some([220, 60, 80, 255]),
                    opacity: 1.0,
                    show_sizes: true,
                    ..DepthProfileOptions::default()
                },
            )
            .unwrap();

        let mut direct = Vec::new();
        chart.build_depth_profile_frame(0, 900, 1.0, 1.0, &mut direct);
        let bid = aeris_charts_render::color::Color::rgba(0, 180, 220, 255).0;
        let ask = aeris_charts_render::color::Color::rgba(220, 60, 80, 255).0;
        let rects = profile_rects(&direct);
        let bid_bars = rects.iter().filter(|&&(_, _, _, c)| c == bid).count();
        let ask_bars = rects.iter().filter(|&&(_, _, _, c)| c == ask).count();
        assert!(
            bid_bars >= 4 && ask_bars >= 4,
            "full ±$100 book should merge into >=4 rows per side instead of collapsing into 1-2 (got bid={bid_bars}, ask={ask_bars})"
        );
        let texts = direct
            .iter()
            .filter_map(|p| match p {
                aeris_charts_render::draw_list::Prim::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .count();
        assert!(
            texts >= 8,
            "legible merged rows should still print compact size labels (got {texts})"
        );
    }

    #[test]
    fn depth_profile_stays_detailed_when_zoomed_far_out() {
        // Same ±$100 book viewed on a $2,500 zoomed-out chart: text-sized rows would crush the
        // depth into <=2 blocks per side, so compact bars step in to keep the liquidity profile visible.
        let mut chart = crate::ChartEngine::new(900.0, 580.0, 1.0);
        chart
            .set_series_data(
                0,
                &[1.0, 2.0, 3.0],
                &[58_850.0; 3],
                &[60_100.0; 3],
                &[57_600.0; 3],
                &[58_850.0; 3],
            )
            .unwrap();
        chart.time_scale.set_width(900.0);
        chart.layout_panes(550.0);
        chart.fit_content();
        chart.set_visible_logical_range(-1.0, 3.0);
        chart.autoscale_visible();

        let stream = chart
            .add_depth_stream(
                "btc_zoomed_out",
                DepthOptions {
                    tick_size: 0.1,
                    max_levels_per_side: 2_000,
                    ..DepthOptions::default()
                },
            )
            .unwrap();
        let bids = (0..1_000)
            .map(|i| level(58_849.9 - i as f64 * 0.1, 1.0, None))
            .collect::<Vec<_>>();
        let asks = (0..1_000)
            .map(|i| level(58_850.0 + i as f64 * 0.1, 1.0, None))
            .collect::<Vec<_>>();
        chart
            .set_depth_snapshot(
                stream,
                DepthSnapshot {
                    timestamp_micros: 1_000_000,
                    sequence: 1,
                    bids,
                    asks,
                },
            )
            .unwrap();
        chart
            .add_depth_profile(
                stream,
                DepthProfileOptions {
                    levels_per_side: 200,
                    max_width: 120.0,
                    bid_rgba: Some([0, 180, 220, 255]),
                    ask_rgba: Some([220, 60, 80, 255]),
                    opacity: 1.0,
                    show_sizes: true,
                    ..DepthProfileOptions::default()
                },
            )
            .unwrap();

        let mut direct = Vec::new();
        chart.build_depth_profile_frame(0, 900, 1.0, 1.0, &mut direct);
        let bid = aeris_charts_render::color::Color::rgba(0, 180, 220, 255).0;
        let ask = aeris_charts_render::color::Color::rgba(220, 60, 80, 255).0;
        let rects = profile_rects(&direct);
        let bid_bars = rects.iter().filter(|&&(_, _, _, c)| c == bid).count();
        let ask_bars = rects.iter().filter(|&&(_, _, _, c)| c == ask).count();
        assert!(
            bid_bars >= 4 && ask_bars >= 4,
            "zoomed-out depth should step down to compact bars instead of 1-2 blocks (got bid={bid_bars}, ask={ask_bars})"
        );
    }

    #[test]
    fn depth_profile_accepts_up_to_1024_levels_per_side() {
        let (mut chart, stream) = profile_chart();
        chart
            .add_depth_profile(
                stream,
                DepthProfileOptions {
                    levels_per_side: 1_024,
                    ..DepthProfileOptions::default()
                },
            )
            .unwrap();
    }
}
