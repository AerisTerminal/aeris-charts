// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Devraj Mahar (Aeris Terminal). Additional terms apply; see NOTICE.

//! Pure, allocation-contained built-in studies: simple and exponential moving averages, the
//! volume histogram with its moving average, and volume profiles.
//!
//! Every other study is a host script (the engine's custom-study runtime). This layer knows
//! nothing about charts, panes, WebAssembly, or rendering. It consumes source columns and returns
//! derived value columns that the headless engine installs as ordinary series. `None` represents
//! the warm-up window.

pub mod volume_profile;

use std::{num::NonZeroUsize, sync::Arc};

/// Simple moving average. The first `period - 1` values are warm-up `None` entries.
pub fn sma(values: &[f64], period: usize) -> Vec<Option<f64>> {
    if period == 0 {
        return vec![None; values.len()];
    }
    let mut out = vec![None; values.len()];
    for i in period - 1..values.len() {
        out[i] = Some(values[i + 1 - period..=i].iter().sum::<f64>() / period as f64);
    }
    out
}

/// Exponential moving average using the standard SMA seed, followed by the EMA recurrence.
pub fn ema(values: &[f64], period: usize) -> Vec<Option<f64>> {
    if period == 0 {
        return vec![None; values.len()];
    }
    let mut out = vec![None; values.len()];
    let mut state = EmaState::default();
    for (i, &value) in values.iter().enumerate() {
        out[i] = ema_step(&mut state, value, period);
    }
    out
}

/// Borrowed canonical source columns used by the private rolling runtime. The engine owns the
/// source storage; this crate owns only formula state and derived output.
#[derive(Clone, Copy)]
pub struct IndicatorInput<'a> {
    pub times: &'a [i64],
    pub open: &'a [f64],
    pub high: &'a [f64],
    pub low: &'a [f64],
    pub close: &'a [f64],
    pub volume: &'a [f64],
}

/// Recursive formulas keep one checkpoint per 1024 rows plus the two tail states needed by
/// current-bar replacement. This is small enough to be negligible at 1M rows while adding at
/// most 1023 rows of work to a historical repair.
const CHECKPOINT_INTERVAL: usize = 1024;

#[derive(Clone, Debug)]
struct Checkpoint<T> {
    row: usize,
    state: T,
}

#[derive(Clone, Debug)]
struct RecursiveHistory<T> {
    checkpoints: Arc<Vec<Checkpoint<T>>>,
    tail: Option<T>,
    before_tail: Option<T>,
    len: usize,
}

impl<T: Clone + Default> RecursiveHistory<T> {
    fn new() -> Self {
        Self {
            checkpoints: Arc::new(Vec::new()),
            tail: None,
            before_tail: None,
            len: 0,
        }
    }

    fn begin(&mut self, n: usize, from: usize) -> (usize, T) {
        let from = from.min(n);
        if n == self.len
            && from + 1 == n
            && let Some(state) = self.before_tail.as_ref()
        {
            if self
                .checkpoints
                .last()
                .is_some_and(|checkpoint| checkpoint.row >= from)
            {
                Arc::make_mut(&mut self.checkpoints).retain(|checkpoint| checkpoint.row < from);
            }
            return (from, state.clone());
        }
        if n >= self.len
            && from == self.len
            && let Some(state) = self.tail.as_ref()
        {
            return (from, state.clone());
        }
        let checkpoint = self
            .checkpoints
            .iter()
            .rposition(|checkpoint| checkpoint.row < from);
        if let Some(position) = checkpoint {
            let checkpoint = &self.checkpoints[position];
            let row = checkpoint.row;
            let saved = checkpoint.state.clone();
            if position + 1 < self.checkpoints.len() {
                Arc::make_mut(&mut self.checkpoints).truncate(position + 1);
            }
            (row + 1, saved)
        } else {
            if !self.checkpoints.is_empty() {
                Arc::make_mut(&mut self.checkpoints).clear();
            }
            (0, T::default())
        }
    }

    fn finish(&mut self, n: usize, tail: Option<T>, before_tail: Option<T>) {
        self.len = n;
        self.tail = tail;
        self.before_tail = before_tail;
    }

    fn checkpoint(&mut self, row: usize, state: T) {
        if (row + 1).is_multiple_of(CHECKPOINT_INTERVAL) {
            Arc::make_mut(&mut self.checkpoints).push(Checkpoint { row, state });
        }
    }

    fn bytes(&self) -> usize {
        self.checkpoints.capacity() * std::mem::size_of::<Checkpoint<T>>()
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct EmaState {
    seen: usize,
    seed_sum: f64,
    value: f64,
}

fn ema_step(state: &mut EmaState, sample: f64, period: usize) -> Option<f64> {
    if !sample.is_finite() {
        return None;
    }
    state.seen += 1;
    if state.seen <= period {
        state.seed_sum += sample;
        if state.seen == period {
            state.value = state.seed_sum / period as f64;
            Some(state.value)
        } else {
            None
        }
    } else {
        let alpha = 2.0 / (period as f64 + 1.0);
        state.value = alpha * sample + (1.0 - alpha) * state.value;
        Some(state.value)
    }
}

/// Sparse incremental EMA state for host-owned indexed sources that may contain hard gaps.
///
/// `None` samples reset the recursive accumulator and emit `None`. A later non-gap run must
/// accumulate a fresh SMA seed before EMA values resume. Historical repairs replay from the nearest
/// sparse checkpoint before `from`, while the writer is called only for the requested suffix.
#[derive(Clone, Debug)]
pub struct IncrementalEmaState {
    period: NonZeroUsize,
    history: RecursiveHistory<EmaState>,
    last_work_rows: usize,
}

impl IncrementalEmaState {
    /// Creates one empty incremental EMA runtime with the supplied non-zero period.
    #[must_use]
    pub fn new(period: NonZeroUsize) -> Self {
        Self {
            period,
            history: RecursiveHistory::new(),
            last_work_rows: 0,
        }
    }

    /// Rebuilds or repairs an indexed source without requiring a contiguous temporary value slice.
    ///
    /// `sample_at` is called for every source row that must be replayed to restore recursive state.
    /// `write` is called only for rows in the requested `from..len` suffix. This lets a host convert
    /// fixed-point values lazily for the rows actually visited and patch only the dirty output range.
    pub fn rebuild_from_indexed<S, W>(
        &mut self,
        len: usize,
        from: usize,
        mut sample_at: S,
        mut write: W,
    ) where
        S: FnMut(usize) -> Option<f64>,
        W: FnMut(usize, Option<f64>),
    {
        let requested = from.min(len);
        let (start, mut accumulator) = self.history.begin(len, requested);
        self.last_work_rows = len.saturating_sub(start);
        let mut tail = None;
        let mut before_tail = None;
        for row in start..len {
            let previous = accumulator;
            let value = match sample_at(row) {
                Some(sample) => ema_step(&mut accumulator, sample, self.period.get()),
                None => {
                    accumulator = EmaState::default();
                    None
                }
            };
            self.history.checkpoint(row, accumulator);
            if row >= requested {
                write(row, value);
            }
            if row + 1 == len {
                tail = Some(accumulator);
                before_tail = (row > 0).then_some(previous);
            }
        }
        self.history.finish(len, tail, before_tail);
    }

    /// Heap bytes retained by sparse recursive checkpoints.
    #[must_use]
    pub fn runtime_bytes(&self) -> usize {
        self.history.bytes()
    }

    /// Number of source rows replayed by the most recent rebuild or repair.
    #[must_use]
    pub fn last_work_rows(&self) -> usize {
        self.last_work_rows
    }
}

/// Maximum number of output columns retained by one built-in indicator runtime.
pub const MAX_OUTPUTS: usize = 5;

#[derive(Clone, Debug)]
enum IncrementalKind {
    Sma {
        period: usize,
    },
    Ema {
        period: usize,
        state: RecursiveHistory<EmaState>,
    },
    Volume {
        period: usize,
        /// Present when the volume average is exponential; `None` keeps the simple window.
        ema_state: Option<RecursiveHistory<EmaState>>,
    },
}

/// Incremental formula state. Output columns are short-lived transfer buffers: a full rebuild
/// moves them into the engine's canonical output series, and tail updates reuse only tail-sized
/// capacity. Historical formula state is sparse rather than source-row aligned.
#[derive(Clone, Debug)]
pub struct IncrementalState {
    kind: IncrementalKind,
    outputs: [Vec<f64>; MAX_OUTPUTS],
    output_from: [usize; MAX_OUTPUTS],
    output_count: usize,
    last_work_rows: usize,
}

impl IncrementalState {
    fn new(kind: IncrementalKind, output_count: usize) -> Self {
        Self {
            kind,
            outputs: std::array::from_fn(|_| Vec::new()),
            output_from: [0; MAX_OUTPUTS],
            output_count,
            last_work_rows: 0,
        }
    }

    pub fn sma(period: usize) -> Self {
        Self::new(IncrementalKind::Sma { period }, 1)
    }

    pub fn ema(period: usize) -> Self {
        Self::new(
            IncrementalKind::Ema {
                period,
                state: RecursiveHistory::new(),
            },
            1,
        )
    }

    /// Volume columns and their moving average, simple or exponential.
    pub fn volume(period: usize, exponential: bool) -> Self {
        Self::new(
            IncrementalKind::Volume {
                period,
                ema_state: exponential.then(RecursiveHistory::new),
            },
            2,
        )
    }

    pub fn output_count(&self) -> usize {
        self.output_count
    }

    pub fn output(&self, index: usize) -> &[f64] {
        self.outputs
            .get(index)
            .filter(|_| index < self.output_count)
            .map(Vec::as_slice)
            .expect("indicator output index")
    }

    pub fn output_from(&self, index: usize) -> usize {
        *self
            .output_from
            .get(index)
            .filter(|_| index < self.output_count)
            .expect("indicator output index")
    }

    pub fn take_output(&mut self, index: usize) -> Vec<f64> {
        assert!(index < self.output_count, "indicator output index");
        std::mem::take(&mut self.outputs[index])
    }

    /// Drop historical transfer capacity after the caller has copied a partial repair. Realtime
    /// batches retain up to 64K rows; larger suffix buffers must not become permanent state.
    pub fn release_transfer_capacity(&mut self) {
        const MAX_RETAINED_ROWS: usize = 65_536;
        for output in &mut self.outputs[..self.output_count] {
            output.clear();
            if output.capacity() > MAX_RETAINED_ROWS {
                output.shrink_to(MAX_RETAINED_ROWS);
            }
        }
    }

    pub fn runtime_bytes(&self) -> usize {
        match &self.kind {
            IncrementalKind::Sma { .. } => 0,
            IncrementalKind::Ema { state, .. } => state.bytes(),
            IncrementalKind::Volume { ema_state, .. } => {
                ema_state.as_ref().map_or(0, RecursiveHistory::bytes)
            }
        }
    }

    pub fn transfer_capacity_bytes(&self) -> usize {
        self.outputs[..self.output_count]
            .iter()
            .map(|output| output.capacity() * std::mem::size_of::<f64>())
            .sum()
    }

    pub fn last_work_rows(&self) -> usize {
        self.last_work_rows
    }

    pub fn rebuild_from(&mut self, input: IndicatorInput<'_>, from: usize) {
        let n = input
            .close
            .len()
            .min(input.times.len())
            .min(input.high.len())
            .min(input.low.len());
        let requested = from.min(n);
        self.last_work_rows = 0;
        let starts = output_starts(&self.kind);
        for (index, &start) in starts.iter().enumerate().take(self.output_count) {
            self.output_from[index] = requested.max(start).min(n);
            self.outputs[index].clear();
            let rows = n - self.output_from[index];
            if self.outputs[index].capacity() < rows {
                self.outputs[index].reserve(rows);
            }
        }

        match &mut self.kind {
            IncrementalKind::Sma { period } => {
                let start = self.output_from[0];
                self.last_work_rows = n - start;
                for row in start..n {
                    let sum = input.close[row + 1 - *period..=row].iter().sum::<f64>();
                    self.outputs[0].push(sum / *period as f64);
                }
            }
            IncrementalKind::Ema { period, state } => {
                let (start, mut accumulator) = state.begin(n, requested);
                self.last_work_rows = n - start;
                let mut tail = None;
                let mut before_tail = None;
                for (row, &close) in input.close.iter().enumerate().take(n).skip(start) {
                    let previous = accumulator;
                    let value = ema_step(&mut accumulator, close, *period);
                    state.checkpoint(row, accumulator);
                    if row >= self.output_from[0] {
                        self.outputs[0].push(value.unwrap_or(f64::NAN));
                    }
                    if row + 1 == n {
                        tail = Some(accumulator);
                        before_tail = (row > 0).then_some(previous);
                    }
                }
                state.finish(n, tail, before_tail);
            }
            IncrementalKind::Volume { period, ema_state } => {
                let volume = input.volume;
                let volume_start = self.output_from[0];
                let average_start = self.output_from[1];
                let column = |row: usize| {
                    if input.close[row].is_finite() {
                        volume.get(row).copied().unwrap_or(0.0).max(0.0)
                    } else {
                        f64::NAN
                    }
                };
                for row in volume_start..n {
                    self.outputs[0].push(column(row));
                }
                if let Some(state) = ema_state {
                    let (start, mut accumulator) = state.begin(n, requested);
                    self.last_work_rows = n.saturating_sub(volume_start.min(start));
                    let mut tail = None;
                    let mut before_tail = None;
                    for row in start..n {
                        let previous = accumulator;
                        let value = ema_step(&mut accumulator, column(row), *period);
                        state.checkpoint(row, accumulator);
                        if row >= average_start {
                            self.outputs[1].push(value.unwrap_or(f64::NAN));
                        }
                        if row + 1 == n {
                            tail = Some(accumulator);
                            before_tail = (row > 0).then_some(previous);
                        }
                    }
                    state.finish(n, tail, before_tail);
                } else {
                    self.last_work_rows = n.saturating_sub(volume_start.min(average_start));
                    for row in average_start..n {
                        let window = &volume[row + 1 - *period..=row];
                        self.outputs[1].push(
                            if input.close[row + 1 - *period..=row]
                                .iter()
                                .all(|v| v.is_finite())
                            {
                                window.iter().map(|value| value.max(0.0)).sum::<f64>()
                                    / *period as f64
                            } else {
                                f64::NAN
                            },
                        );
                    }
                }
            }
        }
    }
}

fn output_starts(kind: &IncrementalKind) -> [usize; MAX_OUTPUTS] {
    match kind {
        IncrementalKind::Sma { period } | IncrementalKind::Ema { period, .. } => {
            [period.saturating_sub(1), 0, 0, 0, 0]
        }
        IncrementalKind::Volume { period, .. } => [0, period.saturating_sub(1), 0, 0, 0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod live_work;
    mod window_exactness;

    #[test]
    fn sma_has_a_warmup_window() {
        assert_eq!(
            sma(&[1.0, 2.0, 3.0, 4.0], 3),
            vec![None, None, Some(2.0), Some(3.0)]
        );
    }

    #[test]
    fn ema_uses_sma_seed() {
        assert_eq!(
            ema(&[1.0, 2.0, 3.0, 5.0], 3),
            vec![None, None, Some(2.0), Some(3.5)]
        );
    }

    #[test]
    fn indexed_ema_resets_on_hard_gaps_and_requires_a_fresh_seed() {
        let samples = [
            Some(1.0),
            Some(2.0),
            Some(3.0),
            Some(4.0),
            None,
            Some(10.0),
            Some(20.0),
            Some(30.0),
            Some(40.0),
        ];
        let mut output = vec![None; samples.len()];
        let mut state = IncrementalEmaState::new(NonZeroUsize::new(3).expect("period"));

        state.rebuild_from_indexed(
            samples.len(),
            0,
            |index| samples[index],
            |index, value| output[index] = value,
        );

        assert_eq!(
            output,
            vec![
                None,
                None,
                Some(2.0),
                Some(3.0),
                None,
                None,
                None,
                Some(20.0),
                Some(30.0),
            ]
        );
    }

    #[test]
    fn indexed_ema_tail_updates_are_constant_work_and_historical_repairs_are_checkpointed() {
        let mut samples = (0..5_000)
            .map(|index| 100.0 + index as f64 * 0.01)
            .collect::<Vec<_>>();
        let mut output = vec![None; samples.len()];
        let mut state = IncrementalEmaState::new(NonZeroUsize::new(20).expect("period"));

        state.rebuild_from_indexed(
            samples.len(),
            0,
            |index| Some(samples[index]),
            |index, value| output[index] = value,
        );
        assert_eq!(output, ema(&samples, 20));
        assert!(state.runtime_bytes() < 4 * 1024);

        let last = samples.len() - 1;
        samples[last] += 3.0;
        state.rebuild_from_indexed(
            samples.len(),
            last,
            |index| Some(samples[index]),
            |index, value| output[index] = value,
        );
        assert_eq!(state.last_work_rows(), 1);
        assert_eq!(output, ema(&samples, 20));

        samples.push(222.0);
        output.push(None);
        let appended = samples.len() - 1;
        state.rebuild_from_indexed(
            samples.len(),
            appended,
            |index| Some(samples[index]),
            |index, value| output[index] = value,
        );
        assert_eq!(state.last_work_rows(), 1);
        assert_eq!(output, ema(&samples, 20));

        let repaired = 2_500;
        samples[repaired] -= 7.5;
        state.rebuild_from_indexed(
            samples.len(),
            repaired,
            |index| Some(samples[index]),
            |index, value| output[index] = value,
        );
        assert!(state.last_work_rows() >= samples.len() - repaired);
        assert!(state.last_work_rows() < samples.len() - repaired + CHECKPOINT_INTERVAL);
        assert_eq!(output, ema(&samples, 20));
    }

    #[test]
    fn indexed_ema_transaction_clone_shares_sparse_checkpoints_for_ordinary_tail_work() {
        let samples = (0..5_000)
            .map(|index| 100.0 + index as f64 * 0.01)
            .collect::<Vec<_>>();
        let mut state = IncrementalEmaState::new(NonZeroUsize::new(20).expect("period"));
        state.rebuild_from_indexed(samples.len(), 0, |index| Some(samples[index]), |_, _| {});

        let mut candidate = state.clone();
        assert!(Arc::ptr_eq(
            &state.history.checkpoints,
            &candidate.history.checkpoints
        ));
        let last = samples.len() - 1;
        candidate.rebuild_from_indexed(
            samples.len(),
            last,
            |index| Some(samples[index]),
            |_, _| {},
        );

        assert_eq!(candidate.last_work_rows(), 1);
        assert!(Arc::ptr_eq(
            &state.history.checkpoints,
            &candidate.history.checkpoints
        ));
    }

    #[test]
    fn an_exponential_volume_average_seeds_on_the_simple_window_then_smooths() {
        let close = [10.0, 11.0, 12.0, 13.0, 14.0];
        let volume = [2.0, 4.0, 6.0, 12.0, -3.0];
        let times = [0, 60, 120, 180, 240];
        let mut state = IncrementalState::volume(3, true);
        state.rebuild_from(
            IndicatorInput {
                times: &times,
                open: &close,
                high: &close,
                low: &close,
                close: &close,
                volume: &volume,
            },
            0,
        );
        assert_eq!(state.output(0), &[2.0, 4.0, 6.0, 12.0, 0.0]);
        assert_eq!(state.output_from(1), 2);
        // Seed: SMA(2, 4, 6) = 4; then alpha 0.5 smooths 12 and the clamped zero.
        assert_eq!(state.output(1), &[4.0, 8.0, 4.0]);
        let expected = ema(&[2.0, 4.0, 6.0, 12.0, 0.0], 3);
        assert_eq!(
            state
                .output(1)
                .iter()
                .copied()
                .map(Some)
                .collect::<Vec<_>>(),
            expected[2..]
        );
    }

    #[test]
    fn an_exponential_volume_average_updates_and_repairs_like_a_fresh_rebuild() {
        let mut close = (0..30)
            .map(|row| {
                if row == 11 {
                    f64::NAN
                } else {
                    100.0 + row as f64
                }
            })
            .collect::<Vec<_>>();
        let mut volume = (0..30)
            .map(|row| (row % 7) as f64 * 10.0)
            .collect::<Vec<_>>();
        let mut times = (0..30).map(|row| row * 60).collect::<Vec<_>>();
        let mut live = IncrementalState::volume(4, true);
        let check =
            |live: &mut IncrementalState, times: &[i64], close: &[f64], volume: &[f64], from| {
                let input = IndicatorInput {
                    times,
                    open: close,
                    high: close,
                    low: close,
                    close,
                    volume,
                };
                live.rebuild_from(input, from);
                let mut fresh = IncrementalState::volume(4, true);
                fresh.rebuild_from(input, 0);
                let tail = |state: &IncrementalState| {
                    let start = close.len() - state.output(1).len();
                    state.output(1)[from.max(start) - start..]
                        .iter()
                        .map(|value| value.to_bits())
                        .collect::<Vec<_>>()
                };
                assert_eq!(tail(live), tail(&fresh), "average from row {from}");
            };
        check(&mut live, &times, &close, &volume, 0);
        for row in 30..36 {
            times.push(row * 60);
            close.push(130.0 + row as f64);
            volume.push(row as f64);
            check(&mut live, &times, &close, &volume, row as usize);
        }
        for replacement in 0..20 {
            let last = volume.len() - 1;
            volume[last] = replacement as f64 * 3.0;
            check(&mut live, &times, &close, &volume, last);
        }
        volume[9] = 500.0;
        check(&mut live, &times, &close, &volume, 9);
        let masked = close
            .iter()
            .zip(&volume)
            .map(|(close, volume)| {
                if close.is_finite() {
                    volume.max(0.0)
                } else {
                    f64::NAN
                }
            })
            .collect::<Vec<_>>();
        let reference = ema(&masked, 4);
        let average = live.output(1);
        let start = close.len() - average.len();
        for (offset, &actual) in average.iter().enumerate() {
            match reference[start + offset] {
                Some(expected) => assert!((actual - expected).abs() < 1e-9),
                None => assert!(actual.is_nan()),
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum TestKind {
        Sma,
        Ema,
        Volume,
    }

    fn expected(kind: TestKind, input: IndicatorInput<'_>) -> Vec<Vec<Option<f64>>> {
        match kind {
            TestKind::Sma => vec![sma(input.close, 5)],
            TestKind::Ema => vec![ema(input.close, 5)],
            TestKind::Volume => {
                let values = (0..input.close.len())
                    .map(|row| {
                        input.close[row]
                            .is_finite()
                            .then(|| input.volume[row].max(0.0))
                    })
                    .collect::<Vec<_>>();
                let average = (0..values.len())
                    .map(|row| {
                        (row >= 4).then(|| {
                            let window = &values[row - 4..=row];
                            if window.iter().all(Option::is_some) {
                                window.iter().map(|v| v.unwrap()).sum::<f64>() / 5.0
                            } else {
                                f64::NAN
                            }
                        })
                    })
                    .collect();
                vec![values, average]
            }
        }
    }

    fn assert_incremental_matches_full(
        states: &mut [(TestKind, IncrementalState)],
        input: IndicatorInput<'_>,
        from: usize,
    ) {
        for (kind, state) in states {
            state.rebuild_from(input, from);
            let expected = expected(*kind, input);
            assert_eq!(state.output_count(), expected.len());
            for (output, expected) in expected.iter().enumerate() {
                let output_from = state.output_from(output);
                assert_eq!(state.output(output).len(), expected.len() - output_from);
                for (offset, (&actual, &expected)) in state
                    .output(output)
                    .iter()
                    .zip(&expected[output_from..])
                    .enumerate()
                {
                    let index = output_from + offset;
                    match expected {
                        Some(expected) if expected.is_nan() => assert!(
                            actual.is_nan(),
                            "{kind:?} output {output} row {index}: expected NaN, got {actual}"
                        ),
                        Some(expected) => assert!(
                            (actual - expected).abs() < 1e-10,
                            "{kind:?} output {output} row {index}: {actual} != {expected}"
                        ),
                        None => assert!(
                            actual.is_nan(),
                            "{kind:?} output {output} row {index}: expected warmup NaN, got {actual}"
                        ),
                    }
                }
            }
        }
    }

    // Deleting source whitespace is an independent metamorphic oracle: the compact run never
    // sees a NaN, so it cannot inherit the gapped formula's accidentally reset/poisoned state.
    fn assert_continues_across_gaps(
        kind: TestKind,
        state: &mut IncrementalState,
        input: IndicatorInput<'_>,
        from: usize,
    ) {
        let kept = (0..input.close.len())
            .filter(|&row| input.close[row].is_finite())
            .collect::<Vec<_>>();
        let times = kept.iter().map(|&row| input.times[row]).collect::<Vec<_>>();
        let open = kept.iter().map(|&row| input.open[row]).collect::<Vec<_>>();
        let high = kept.iter().map(|&row| input.high[row]).collect::<Vec<_>>();
        let low = kept.iter().map(|&row| input.low[row]).collect::<Vec<_>>();
        let close = kept.iter().map(|&row| input.close[row]).collect::<Vec<_>>();
        let volume = kept
            .iter()
            .map(|&row| input.volume[row])
            .collect::<Vec<_>>();
        let compact = expected(
            kind,
            IndicatorInput {
                times: &times,
                open: &open,
                high: &high,
                low: &low,
                close: &close,
                volume: &volume,
            },
        );
        let actual = expected(kind, input);
        state.rebuild_from(input, from);
        assert_eq!(actual.len(), compact.len(), "{kind:?} output count");
        for output in 0..actual.len() {
            let mut compact_row = 0;
            for (row, &observed) in actual[output].iter().enumerate() {
                let want = if kept.binary_search(&row).is_ok() {
                    let value = compact[output][compact_row];
                    compact_row += 1;
                    value
                } else {
                    None
                };
                let compare = |found: Option<f64>, path: &str| match (
                    want.filter(|v| v.is_finite()),
                    found.filter(|v| v.is_finite()),
                ) {
                    (None, None) => {}
                    (Some(a), Some(b)) if (a - b).abs() <= 1e-9 * a.abs().max(1.0) => {}
                    _ => panic!("{kind:?} {path} output {output} row {row}: {found:?} != {want:?}"),
                };
                compare(observed, "batch");
                let incremental = if row >= state.output_from(output) {
                    Some(state.output(output)[row - state.output_from(output)])
                } else {
                    None
                };
                if row >= from {
                    compare(incremental, "incremental");
                }
            }
        }
    }

    #[test]
    fn ema_family_deleted_rows_oracle() {
        gap_family_oracle(&[(TestKind::Ema, IncrementalState::ema(5))]);
    }

    #[test]
    fn window_kinds_blank_until_their_input_windows_clear() {
        let kinds = [TestKind::Sma];
        let lookback = |_kind, _output| 4;
        for (n, gap) in [
            (220, 75..76),      // single interior row
            (220, 75..77),      // consecutive rows
            (220, 75..80),      // exactly the five-row lag
            (220, 75..83),      // longer than the lag
            (220, 75..109),     // exactly the largest 34-row moving window
            (220, 75..111),     // longer than the largest moving window
            (220, 3..5),        // warm-up
            (1100, 1023..1026), // across a checkpoint
        ] {
            let times = (0..n as i64).collect::<Vec<_>>();
            let mut close = (0..n)
                .map(|row| 100.0 + (row as f64 * 0.33).sin() * 2.0 + row as f64 * 0.13)
                .collect::<Vec<_>>();
            let mut high = close.iter().map(|v| v + 1.0).collect::<Vec<_>>();
            let mut low = close.iter().map(|v| v - 1.0).collect::<Vec<_>>();
            let volume = (0..n).map(|row| (row % 11 + 2) as f64).collect::<Vec<_>>();
            for row in gap.clone() {
                close[row] = f64::NAN;
                high[row] = f64::NAN;
                low[row] = f64::NAN;
            }
            let input = IndicatorInput {
                times: &times,
                open: &close,
                high: &high,
                low: &low,
                close: &close,
                volume: &volume,
            };
            let kept = (0..n)
                .filter(|&row| close[row].is_finite())
                .collect::<Vec<_>>();
            let compact_times = kept.iter().map(|&row| times[row]).collect::<Vec<_>>();
            let compact_close = kept.iter().map(|&row| close[row]).collect::<Vec<_>>();
            let compact_high = kept.iter().map(|&row| high[row]).collect::<Vec<_>>();
            let compact_low = kept.iter().map(|&row| low[row]).collect::<Vec<_>>();
            let compact_volume = kept.iter().map(|&row| volume[row]).collect::<Vec<_>>();
            let compact = IndicatorInput {
                times: &compact_times,
                open: &compact_close,
                high: &compact_high,
                low: &compact_low,
                close: &compact_close,
                volume: &compact_volume,
            };
            for kind in kinds {
                let full = expected(kind, input);
                let deleted = expected(kind, compact);
                let mut states = all_test_states();
                let state = &mut states
                    .iter_mut()
                    .find(|(candidate, _)| *candidate == kind)
                    .expect("window kind has an incremental state")
                    .1;
                state.rebuild_from(input, 0);
                for (output, values) in full.iter().enumerate() {
                    assert!(
                        gap.clone()
                            .all(|row| !values[row].is_some_and(f64::is_finite)),
                        "{kind:?} output {output} emits in {gap:?}"
                    );
                    for row in gap.clone() {
                        if row >= state.output_from(output) {
                            assert!(
                                state.output(output)[row - state.output_from(output)].is_nan(),
                                "{kind:?} incremental output {output} emits in {gap:?} at {row}"
                            );
                        }
                    }
                    let lag = lookback(kind, output);
                    for (row, value) in values
                        .iter()
                        .enumerate()
                        .take((gap.end + lag).min(n))
                        .skip(gap.end)
                    {
                        assert!(
                            !value.is_some_and(f64::is_finite),
                            "{kind:?} output {output} reads {gap:?} at row {row}"
                        );
                        if row >= state.output_from(output) {
                            assert!(
                                state.output(output)[row - state.output_from(output)].is_nan(),
                                "{kind:?} incremental output {output} reads {gap:?} at row {row}"
                            );
                        }
                    }
                    // Check the FIRST cleared row and EVERY subsequent row, rather
                    // than sampling a late row that hides positional lag errors.
                    for (row, value) in values.iter().enumerate().skip(gap.end + lag) {
                        let observed = value.filter(|v| v.is_finite());
                        let compact_row = row - (gap.end - gap.start);
                        let want = deleted[output][compact_row].filter(|v| v.is_finite());
                        match (observed, want) {
                            (None, None) => {}
                            (Some(a), Some(b)) if (a - b).abs() <= 1e-9 * b.abs().max(1.0) => {}
                            _ => panic!(
                                "{kind:?} output {output} gap {gap:?} row {row}: {observed:?} != {want:?}"
                            ),
                        }
                        let actual = state.output(output)[row - state.output_from(output)];
                        assert!(
                            (actual.is_nan() && want.is_none())
                                || want
                                    .is_some_and(|v| (actual - v).abs() <= 1e-9 * v.abs().max(1.0)),
                            "{kind:?} incremental gap {gap:?} row {row}: {actual:?} != {want:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn sliding_window_states_match_dense_on_seeded_degenerate_series() {
        // Fixed seed, including long flat runs straddling the 1,024-row
        // checkpoint, near-flat and large prices, alternating moves, and
        // gaps. Check every physical row, not just the final recovered row.
        let window_kinds = [TestKind::Sma, TestKind::Volume];
        let n = 1300;
        let times = (0..n as i64).map(|row| row * 3_600).collect::<Vec<_>>();
        for shape in 0..4 {
            for gaps in [false, true] {
                let mut seed = 0xc015_5206_u64;
                let mut close = Vec::with_capacity(n);
                let mut high = Vec::with_capacity(n);
                let mut low = Vec::with_capacity(n);
                let mut volume = Vec::with_capacity(n);
                for row in 0..n {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    let small = (seed % 11) as f64 - 5.0;
                    let price = match shape {
                        0 => 100.0 + ((row / 109) % 3) as f64 * 0.01,
                        1 => 100.0 + small * 1e-8,
                        2 => 1e6 + small * 1e-7,
                        _ => 1e6 + if row % 2 == 0 { 0.001 } else { -0.001 },
                    };
                    let gap = gaps && [7, 171, 333, 899, 1021, 1022, 1090].contains(&row);
                    close.push(if gap { f64::NAN } else { price });
                    high.push(if gap { f64::NAN } else { price + 0.5 });
                    low.push(if gap { f64::NAN } else { price - 0.5 });
                    volume.push(if row % 17 == 0 {
                        0.0
                    } else {
                        (seed % 47 + 1) as f64
                    });
                }
                let input = IndicatorInput {
                    times: &times,
                    open: &close,
                    high: &high,
                    low: &low,
                    close: &close,
                    volume: &volume,
                };
                for (kind, mut state) in all_test_states()
                    .into_iter()
                    .filter(|(kind, _)| window_kinds.contains(kind))
                {
                    state.rebuild_from(input, 0);
                    let dense = expected(kind, input);
                    for (output, expected) in dense.iter().enumerate() {
                        for (row, &value) in
                            expected.iter().enumerate().skip(state.output_from(output))
                        {
                            let actual = state.output(output)[row - state.output_from(output)];
                            match value {
                                Some(value) if value.is_finite() => assert!(
                                    actual.is_finite()
                                        && (actual - value).abs()
                                            <= 1e-12_f64.max(1e-9 * value.abs()),
                                    "{kind:?} shape={shape} gaps={gaps} out={output} row={row}: {actual} != {value}"
                                ),
                                _ => assert!(
                                    actual.is_nan(),
                                    "{kind:?} shape={shape} gaps={gaps} out={output} row={row}: expected whitespace, got {actual}"
                                ),
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn seeded_parameterized_gap_oracle_covers_window_and_continue_kinds() {
        // A compact (gap rows deleted) run is independent of whitespace handling.
        // Fixed seeds and small bounded series keep the complete catalog inexpensive.
        let kinds = all_test_states();
        assert_eq!(kinds.len(), 3, "update the oracle when a kind is added");
        for seed in [0x4b53_5421_u64, 0x8acd_2026] {
            let mut random = seed;
            let mut next = || {
                random ^= random << 13;
                random ^= random >> 7;
                random ^= random << 17;
                random
            };
            for (kind, _) in &kinds {
                // Valid short and long periods, plus independent multi-term settings.
                let period = if next() & 1 == 0 {
                    3 + next() as usize % 8
                } else {
                    18 + next() as usize % 15
                };
                // The former catalog drew two multi-term settings here. Keep consuming them so
                // the SMA and EMA cases stay on the same seeded parameters.
                let _ = next();
                let _ = next();
                for shape in 0..10 {
                    let n = 155;
                    let mut close = (0..n)
                        .map(|row| {
                            100.0
                                + row as f64 * 0.09
                                + (row as f64 * 0.29 + seed as f64 * 1e-9).sin() * 2.0
                        })
                        .collect::<Vec<_>>();
                    let mut high = close.iter().map(|v| v + 1.4).collect::<Vec<_>>();
                    let mut low = close.iter().map(|v| v - 1.1).collect::<Vec<_>>();
                    let mut volume = (0..n)
                        .map(|row| 3.0 + (row * 7 % 19) as f64)
                        .collect::<Vec<_>>();
                    let times = (0..n as i64).map(|row| row * 3_600).collect::<Vec<_>>();
                    let middle = 64 + next() as usize % 16;
                    // Retain real candles for the baseline repair, including degenerate
                    // candles; the only difference in that path is the introduced gaps.
                    match shape {
                        5 => {
                            for row in middle - 40..middle + 42 {
                                high[row] = 100.0;
                                low[row] = 100.0;
                                close[row] = 100.0;
                            }
                        }
                        6 => {
                            for row in middle - 40..middle {
                                high[row] = 102.0;
                                low[row] = 98.0;
                                close[row] = 101.0;
                            }
                            for row in middle + 1..middle + 42 {
                                high[row] = 100.0;
                                low[row] = 100.0;
                                close[row] = 100.0;
                            }
                        }
                        7 => {
                            close.fill(100.0);
                            for row in middle - 38..middle + 40 {
                                high[row] = 100.0;
                                low[row] = 100.0;
                            }
                        }
                        8 => {
                            volume[middle - 42..middle + 42].fill(0.0);
                        }
                        9 => {
                            for row in middle - 38..middle + 40 {
                                close[row] = 100.0;
                                high[row] = 100.0;
                                low[row] = 100.0;
                                volume[row] = 0.0;
                            }
                        }
                        _ => {}
                    }
                    let initial_close = close.clone();
                    let initial_high = high.clone();
                    let initial_low = low.clone();
                    let gaps: Vec<usize> = match shape {
                        0 => vec![middle],
                        1 => vec![middle, middle + 1],
                        2 => vec![1, 2, 3],
                        3 => vec![middle, middle + 1, middle + 4, middle + 5],
                        4 => vec![n - 4, n - 3],
                        _ => vec![middle],
                    };
                    for &row in &gaps {
                        close[row] = f64::NAN;
                        high[row] = f64::NAN;
                        low[row] = f64::NAN;
                    }
                    let input = IndicatorInput {
                        times: &times,
                        open: &close,
                        high: &high,
                        low: &low,
                        close: &close,
                        volume: &volume,
                    };
                    let kept = (0..n).filter(|row| !gaps.contains(row)).collect::<Vec<_>>();
                    let compact_times = kept.iter().map(|&row| times[row]).collect::<Vec<_>>();
                    let compact_close = kept.iter().map(|&row| close[row]).collect::<Vec<_>>();
                    let compact_high = kept.iter().map(|&row| high[row]).collect::<Vec<_>>();
                    let compact_low = kept.iter().map(|&row| low[row]).collect::<Vec<_>>();
                    let compact_volume = kept.iter().map(|&row| volume[row]).collect::<Vec<_>>();
                    let compact = IndicatorInput {
                        times: &compact_times,
                        open: &compact_close,
                        high: &compact_high,
                        low: &compact_low,
                        close: &compact_close,
                        volume: &compact_volume,
                    };
                    let (full, mut state) = parameterized_gap_case(*kind, period, input);
                    let (deleted, _) = parameterized_gap_case(*kind, period, compact);
                    let mut repaired = state.clone();
                    state.rebuild_from(input, 0);
                    repaired.rebuild_from(
                        IndicatorInput {
                            times: &times,
                            open: &initial_close,
                            high: &initial_high,
                            low: &initial_low,
                            close: &initial_close,
                            volume: &volume,
                        },
                        0,
                    );
                    repaired.rebuild_from(input, gaps[0]);
                    for (output, values) in full.iter().enumerate() {
                        let width = gap_window_width(*kind, output, period);
                        let mut compact_row = 0;
                        for (row, &value) in values.iter().enumerate() {
                            let is_gap = gaps.contains(&row);
                            let window_has_gap = width.is_some_and(|width| {
                                row + 1 >= width
                                    && gaps.iter().any(|&gap| gap <= row && row - gap < width)
                            });
                            let want = if is_gap || window_has_gap {
                                None
                            } else {
                                deleted[output][compact_row].filter(|v| v.is_finite())
                            };
                            if !is_gap {
                                compact_row += 1;
                            }
                            let check = |found: Option<f64>, path: &str| {
                                let found = found.filter(|v| v.is_finite());
                                assert!(
                                    matches!((found, want), (None, None) | (Some(_), Some(_)))
                                        && found.zip(want).is_none_or(|(a, b)| {
                                            (a - b).abs() <= 1e-9 * b.abs().max(1.0)
                                        }),
                                    "{kind:?} {path} seed {seed:#x} period {period} shape {shape} output {output} row {row}: {found:?} != {want:?}, width {width:?}"
                                );
                            };
                            check(value, "dense");
                            let from = state.output_from(output);
                            check(
                                (row >= from).then(|| state.output(output)[row - from]),
                                "incremental",
                            );
                            if row >= gaps[0] {
                                let from = repaired.output_from(output);
                                check(
                                    (row >= from).then(|| repaired.output(output)[row - from]),
                                    "incremental repair",
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    fn gap_window_width(kind: TestKind, output: usize, period: usize) -> Option<usize> {
        Some(match kind {
            TestKind::Volume => {
                if output == 0 {
                    1
                } else {
                    period
                }
            }
            TestKind::Sma => period,
            TestKind::Ema => return None, // Recursive kinds use every compact row.
        })
    }

    fn parameterized_gap_case(
        kind: TestKind,
        period: usize,
        input: IndicatorInput<'_>,
    ) -> (Vec<Vec<Option<f64>>>, IncrementalState) {
        let c = input.close;
        let v = input.volume;
        let p = period;
        match kind {
            TestKind::Sma => (vec![sma(c, p)], IncrementalState::sma(p)),
            TestKind::Ema => (vec![ema(c, p)], IncrementalState::ema(p)),
            TestKind::Volume => {
                let values = v
                    .iter()
                    .zip(c)
                    .map(|(&volume, &close)| close.is_finite().then_some(volume.max(0.0)))
                    .collect::<Vec<_>>();
                let average = (0..c.len())
                    .map(|row| {
                        if row + 1 < p {
                            None
                        } else {
                            let window = &values[row + 1 - p..=row];
                            Some(if window.iter().all(Option::is_some) {
                                window.iter().map(|item| item.unwrap()).sum::<f64>() / p as f64
                            } else {
                                f64::NAN
                            })
                        }
                    })
                    .collect();
                (vec![values, average], IncrementalState::volume(p, false))
            }
        }
    }

    #[test]
    fn volume_follows_declared_gap_rules() {
        // Volume: instantaneous volume, and a 5-row volume-average window.
        let kinds = [(TestKind::Volume, 5)];
        let n = 225;
        let times = (0..n as i64).map(|row| row * 3_600).collect::<Vec<_>>();
        let mut close = (0..n)
            .map(|row| 100.0 + row as f64 * 0.15 + (row as f64 * 0.23).sin())
            .collect::<Vec<_>>();
        let mut high = close.iter().map(|v| v + 1.0).collect::<Vec<_>>();
        let mut low = close.iter().map(|v| v - 1.0).collect::<Vec<_>>();
        let volume = (0..n).map(|row| (row % 11 + 2) as f64).collect::<Vec<_>>();
        for row in 75..77 {
            close[row] = f64::NAN;
            high[row] = f64::NAN;
            low[row] = f64::NAN;
        }
        let input = IndicatorInput {
            times: &times,
            open: &close,
            high: &high,
            low: &low,
            close: &close,
            volume: &volume,
        };
        let kept = (0..n)
            .filter(|&row| close[row].is_finite())
            .collect::<Vec<_>>();
        let compact_times = kept.iter().map(|&row| times[row]).collect::<Vec<_>>();
        let compact_close = kept.iter().map(|&row| close[row]).collect::<Vec<_>>();
        let compact_high = kept.iter().map(|&row| high[row]).collect::<Vec<_>>();
        let compact_low = kept.iter().map(|&row| low[row]).collect::<Vec<_>>();
        let compact_volume = kept.iter().map(|&row| volume[row]).collect::<Vec<_>>();
        let compact = IndicatorInput {
            times: &compact_times,
            open: &compact_close,
            high: &compact_high,
            low: &compact_low,
            close: &compact_close,
            volume: &compact_volume,
        };
        for (kind, width) in kinds {
            let actual = expected(kind, input);
            let deleted = expected(kind, compact);
            for (output, values) in actual.iter().enumerate() {
                for (row, &value) in values.iter().enumerate().take(77).skip(75) {
                    assert!(
                        !value.is_some_and(f64::is_finite),
                        "{kind:?} output {output} at gap {row}"
                    );
                }
                for row in 76 + width..n {
                    let observed = values[row].filter(|v| v.is_finite());
                    let want = deleted[output][row - 2].filter(|v| v.is_finite());
                    match (observed, want) {
                        (None, None) => {}
                        (Some(a), Some(b)) if (a - b).abs() <= 1e-9 * b.abs().max(1.0) => {}
                        _ => panic!("{kind:?} output {output} row {row}: {observed:?} != {want:?}"),
                    }
                }
            }
        }
    }

    fn gap_family_oracle(kinds: &[(TestKind, IncrementalState)]) {
        let n = 1100;
        let times = (0..n as i64).collect::<Vec<_>>();
        let mut close = (0..n)
            .map(|row| 100.0 + (row as f64 * 0.43).sin() * 3.0 + row as f64 * 0.05)
            .collect::<Vec<_>>();
        let mut high = close.iter().map(|v| v + 1.4).collect::<Vec<_>>();
        let mut low = close.iter().map(|v| v - 1.2).collect::<Vec<_>>();
        let volume = (0..n).map(|row| (row % 13 + 1) as f64).collect::<Vec<_>>();
        for &gap in &[3, 29, 70, 71, 72, 1023, 1024, 1025] {
            close[gap] = f64::NAN;
            high[gap] = f64::NAN;
            low[gap] = f64::NAN;
        }
        // Inverted but finite ranges are observations; a missing required field is not.
        high[8] = low[8] - 0.5;
        high[31] = f64::NAN;
        low[37] = f64::NAN;
        close[43] = f64::NAN;
        for &(kind, ref fresh_state) in kinds {
            let mut state = fresh_state.clone();
            let check =
                |state: &mut IncrementalState, close: &[f64], high: &[f64], low: &[f64], from| {
                    assert_continues_across_gaps(
                        kind,
                        state,
                        IndicatorInput {
                            times: &times,
                            open: close,
                            high,
                            low,
                            close,
                            volume: &volume,
                        },
                        from,
                    );
                };
            // Each prefix is an append, including the whitespace tip and the first post-gap row.
            for len in 1..=36 {
                assert_continues_across_gaps(
                    kind,
                    &mut state,
                    IndicatorInput {
                        times: &times[..len],
                        open: &close[..len],
                        high: &high[..len],
                        low: &low[..len],
                        close: &close[..len],
                        volume: &volume[..len],
                    },
                    len - 1,
                );
            }
            check(&mut state, &close, &high, &low, 36);
            close[1099] = f64::NAN;
            high[1099] = f64::NAN;
            low[1099] = f64::NAN;
            check(&mut state, &close, &high, &low, 1099);
            close[1099] = 151.0;
            high[1099] = 153.0;
            low[1099] = 149.0;
            check(&mut state, &close, &high, &low, 1099);
            close[1024] = 124.0;
            high[1024] = 126.0;
            low[1024] = 122.0;
            check(&mut state, &close, &high, &low, 1024);
            close[1010] = f64::NAN;
            high[1010] = f64::NAN;
            low[1010] = f64::NAN;
            check(&mut state, &close, &high, &low, 1010);
            close[1010] = 138.0;
            high[1010] = 140.0;
            low[1010] = 136.0;
            check(&mut state, &close, &high, &low, 1010);
            // Restore the shared fixture for the next kind.
            close[1099] = 100.0 + (1099.0_f64 * 0.43).sin() * 3.0 + 1099.0 * 0.05;
            high[1099] = close[1099] + 1.4;
            low[1099] = close[1099] - 1.2;
            close[1024] = f64::NAN;
            high[1024] = f64::NAN;
            low[1024] = f64::NAN;
            close[1010] = 100.0 + (1010.0_f64 * 0.43).sin() * 3.0 + 1010.0 * 0.05;
            high[1010] = close[1010] + 1.4;
            low[1010] = close[1010] - 1.2;
        }
    }

    #[test]
    fn every_scalar_kind_has_whitespace_gap_rows_and_matches_incremental_after_repairs() {
        let mut states = all_test_states();
        let n = 1100;
        let mut times = (0..n as i64).map(|row| row * 3_600).collect::<Vec<_>>();
        let mut close = (0..n)
            .map(|row| 100.0 + (row as f64 * 0.43).sin() * 3.0 + row as f64 * 0.05)
            .collect::<Vec<_>>();
        let mut high = close.iter().map(|v| v + 1.4).collect::<Vec<_>>();
        let mut low = close.iter().map(|v| v - 1.2).collect::<Vec<_>>();
        let mut volume = (0..n).map(|row| (row % 13 + 1) as f64).collect::<Vec<_>>();
        // Two rows, the 52-row Ichimoku window, longer than the window, and a
        // run straddling the 1024-row checkpoint (including warm-up and tip gaps).
        for row in (3..5).chain(70..122).chain(140..204).chain(1023..1026) {
            close[row] = f64::NAN;
            high[row] = f64::NAN;
            low[row] = f64::NAN;
        }
        let input = IndicatorInput {
            times: &times,
            open: &close,
            high: &high,
            low: &low,
            close: &close,
            volume: &volume,
        };
        assert_incremental_matches_full(&mut states, input, 0);
        for (kind, state) in &states {
            let batch = expected(*kind, input);
            for (output, batch_output) in batch.iter().enumerate().take(state.output_count()) {
                for row in (3..5).chain(70..122).chain(140..204).chain(1023..1026) {
                    assert!(
                        !batch_output[row].is_some_and(f64::is_finite),
                        "{kind:?} batch output {output} gap row {row}"
                    );
                    if row >= state.output_from(output) {
                        assert!(
                            state.output(output)[row - state.output_from(output)].is_nan(),
                            "{kind:?} incremental output {output} gap row {row}"
                        );
                    }
                }
            }
        }
        // All kinds are checked on both sides of a sparse checkpoint, on
        // a newly created gap, on a filled gap, and after a whitespace tip
        // is followed by another append.
        let check = |states: &mut [(TestKind, IncrementalState)],
                     times: &[i64],
                     close: &[f64],
                     high: &[f64],
                     low: &[f64],
                     volume: &[f64],
                     from: usize| {
            assert_incremental_matches_full(
                states,
                IndicatorInput {
                    times,
                    open: close,
                    high,
                    low,
                    close,
                    volume,
                },
                from,
            );
        };
        close[1024] = 149.0;
        high[1024] = 150.4;
        low[1024] = 147.8;
        check(&mut states, &times, &close, &high, &low, &volume, 1024);
        close[1010] = f64::NAN;
        high[1010] = f64::NAN;
        low[1010] = f64::NAN;
        check(&mut states, &times, &close, &high, &low, &volume, 1010);
        close[1010] = 148.0;
        high[1010] = 149.4;
        low[1010] = 146.8;
        check(&mut states, &times, &close, &high, &low, &volume, 1010);
        close[1099] = f64::NAN;
        high[1099] = f64::NAN;
        low[1099] = f64::NAN;
        check(&mut states, &times, &close, &high, &low, &volume, 1099);
        times.push(1100 * 3_600);
        close.push(155.0);
        high.push(156.4);
        low.push(153.8);
        volume.push(3.0);
        check(&mut states, &times, &close, &high, &low, &volume, 1100);
    }
    #[test]
    fn every_runtime_mutation_matches_fresh_full_recomputation() {
        let mut states = all_test_states();
        let mut times = (0..40).map(|index| index * 3_600).collect::<Vec<_>>();
        let mut close = (0..40)
            .map(|index| 100.0 + (index as f64 * 0.37).sin() * 8.0 + index as f64 * 0.1)
            .collect::<Vec<_>>();
        let mut high = close.iter().map(|value| value + 1.5).collect::<Vec<_>>();
        let mut low = close.iter().map(|value| value - 1.25).collect::<Vec<_>>();
        let mut volume = (0..40).map(|index| (index % 7) as f64).collect::<Vec<_>>();

        let check = |states: &mut [(TestKind, IncrementalState)],
                     times: &[i64],
                     high: &[f64],
                     low: &[f64],
                     close: &[f64],
                     volume: &[f64],
                     from| {
            assert_incremental_matches_full(
                states,
                IndicatorInput {
                    times,
                    open: close,
                    high,
                    low,
                    close,
                    volume,
                },
                from,
            );
        };

        check(&mut states, &times, &high, &low, &close, &volume, 0);

        times.push(40 * 3_600);
        close.push(108.0);
        high.push(109.0);
        low.push(106.0);
        volume.push(0.0);
        check(&mut states, &times, &high, &low, &close, &volume, 40);

        for index in 41..50 {
            times.push(index * 3_600);
            close.push(100.0 + index as f64 * 0.2);
            high.push(close[index as usize] + 1.0);
            low.push(close[index as usize] - 1.0);
            volume.push((index % 5) as f64);
        }
        check(&mut states, &times, &high, &low, &close, &volume, 41);

        for replacement in 0..1_000 {
            let last = close.len() - 1;
            close[last] = 111.0 + replacement as f64 * 0.001;
            high[last] = close[last] + 2.0;
            low[last] = close[last] - 2.0;
            volume[last] = (replacement % 11) as f64;
            check(&mut states, &times, &high, &low, &close, &volume, last);
        }

        close[17] += 4.0;
        high[17] = close[17] + 1.0;
        low[17] = close[17] - 1.0;
        check(&mut states, &times, &high, &low, &close, &volume, 17);

        let last_ten = close.len() - 10;
        close[last_ten] -= 2.5;
        high[last_ten] = close[last_ten] + 1.0;
        low[last_ten] = close[last_ten] - 1.0;
        check(&mut states, &times, &high, &low, &close, &volume, last_ten);

        close[2] += 1.75;
        high[2] = close[2] + 1.0;
        low[2] = close[2] - 1.0;
        check(&mut states, &times, &high, &low, &close, &volume, 2);

        times.insert(9, times[8] + 1_800);
        close.insert(9, 93.0);
        high.insert(9, 95.0);
        low.insert(9, 91.0);
        volume.insert(9, 3.0);
        check(&mut states, &times, &high, &low, &close, &volume, 9);

        times.truncate(23);
        close.truncate(23);
        high.truncate(23);
        low.truncate(23);
        volume.truncate(23);
        check(&mut states, &times, &high, &low, &close, &volume, 23);

        times = (0..31).map(|index| 86_400 + index * 1_800).collect();
        close = (0..31).map(|index| 80.0 + index as f64 * 0.75).collect();
        high = close.iter().map(|value| value + 3.0).collect();
        low = close.iter().map(|value| value - 2.0).collect();
        volume = (0..31).map(|index| (index % 4 + 1) as f64).collect();
        check(&mut states, &times, &high, &low, &close, &volume, 0);
    }

    #[test]
    fn new_studies_repair_gaps_across_sparse_checkpoints() {
        let mut states = all_test_states();
        let times = (0..1100).map(i64::from).collect::<Vec<_>>();
        let mut close = (0..1100)
            .map(|row| 100.0 + (row as f64 / 7.0).sin() * 4.0)
            .collect::<Vec<_>>();
        let mut high = close.iter().map(|value| value + 2.0).collect::<Vec<_>>();
        let mut low = close.iter().map(|value| value - 2.0).collect::<Vec<_>>();
        let volume = vec![1.0; 1100];
        let check = |states: &mut [(TestKind, IncrementalState)],
                     close: &[f64],
                     high: &[f64],
                     low: &[f64],
                     from| {
            assert_incremental_matches_full(
                states,
                IndicatorInput {
                    times: &times,
                    open: close,
                    high,
                    low,
                    close,
                    volume: &volume,
                },
                from,
            );
        };
        check(&mut states, &close, &high, &low, 0);
        close[1030] = f64::NAN;
        high[1030] = f64::NAN;
        low[1030] = f64::NAN;
        check(&mut states, &close, &high, &low, 1030);
        close[1030] = 99.0;
        high[1030] = 101.0;
        low[1030] = 97.0;
        check(&mut states, &close, &high, &low, 1030);
        close[1099] += 3.0;
        high[1099] += 3.0;
        low[1099] += 3.0;
        check(&mut states, &close, &high, &low, 1099);
    }

    #[test]
    fn every_study_handles_short_inputs_and_gap_repair() {
        let mut states = all_test_states();
        let times = (0..80).map(i64::from).collect::<Vec<_>>();
        let mut close = (0..80)
            .map(|row| 100.0 + row as f64 * 0.1 + (row as f64 * 0.37).sin())
            .collect::<Vec<_>>();
        let mut high = close.iter().map(|value| value + 1.0).collect::<Vec<_>>();
        let mut low = close.iter().map(|value| value - 1.0).collect::<Vec<_>>();
        let volume = vec![5.0; 80];
        let check = |states: &mut [(TestKind, IncrementalState)],
                     n: usize,
                     close: &[f64],
                     high: &[f64],
                     low: &[f64],
                     from: usize| {
            assert_incremental_matches_full(
                states,
                IndicatorInput {
                    times: &times[..n],
                    open: &close[..n],
                    high: &high[..n],
                    low: &low[..n],
                    close: &close[..n],
                    volume: &volume[..n],
                },
                from,
            );
        };
        for len in [0, 1, 4, 80] {
            check(&mut states, len, &close, &high, &low, 0);
        }
        for (row, value) in [
            (24, f64::NAN), // create a historical gap
            (32, f64::NAN), // create another gap inside the short windows
            (79, f64::NAN), // replace the tip with whitespace
            (79, 119.0),    // fill the tip
            (24, 112.0),    // fill the historical gap
            (32, 114.0),
        ] {
            close[row] = value;
            high[row] = if value.is_finite() {
                value + 1.0
            } else {
                f64::NAN
            };
            low[row] = if value.is_finite() {
                value - 1.0
            } else {
                f64::NAN
            };
            check(&mut states, 80, &close, &high, &low, row);
            if !value.is_finite() {
                for (kind, state) in &states {
                    for output in 0..state.output_count() {
                        if row >= state.output_from(output) {
                            assert!(
                                state.output(output)[row - state.output_from(output)].is_nan(),
                                "{kind:?} output {output} emits at gap row {row}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn i1_and_i2_reference_fixture_covers_catalog_outputs() {
        // These values are a fixed external reference fixture. The assertions intentionally do
        // not call the dense formula functions, so a shared implementation defect cannot make
        // the incremental and reference paths agree by construction.
        let rows = 60;
        let times = (0..rows)
            .map(|index| index as i64 * 86_400)
            .collect::<Vec<_>>();
        let close = (0..rows)
            .map(|index| 100.0 + (index as f64 * 0.63).sin() * 5.0 + index as f64 * 0.08)
            .collect::<Vec<_>>();
        let open = close
            .iter()
            .enumerate()
            .map(|(index, value)| value + (index as f64 * 0.41).cos() * 0.7)
            .collect::<Vec<_>>();
        let high = close.iter().map(|value| value + 1.4).collect::<Vec<_>>();
        let low = close.iter().map(|value| value - 1.1).collect::<Vec<_>>();
        let volume = (0..rows)
            .map(|index| (index % 9 + 1) as f64 * 10.0)
            .collect::<Vec<_>>();
        let input = IndicatorInput {
            times: &times,
            open: &open,
            high: &high,
            low: &low,
            close: &close,
            volume: &volume,
        };
        let assert_final =
            |label: &str, mut state: IncrementalState, output: usize, expected: f64| {
                state.rebuild_from(input, 0);
                let actual = *state.output(output).last().expect("reference output row");
                assert!(
                    (actual - expected).abs() < 1e-9,
                    "{label}: {actual} != {expected}"
                );
            };

        // Independently calculated from the fixture OHLCV rows (not from dense indicator
        // implementations).
        assert_final("SMA", IncrementalState::sma(5), 0, 101.40892465759661);
        assert_final("EMA", IncrementalState::ema(5), 0, 101.96328975462541);
        assert_final("Volume", IncrementalState::volume(5, false), 0, 60.0);
        assert_final("Volume MA", IncrementalState::volume(5, false), 1, 40.0);
    }

    #[test]
    fn million_row_ema_runtime_is_sparse_and_tail_updates_are_constant_work() {
        let rows = 1_000_000;
        let times = (0..rows).map(|row| row as i64 * 60).collect::<Vec<_>>();
        let close = (0..rows)
            .map(|row| 100.0 + (row as f64 * 0.01).sin())
            .collect::<Vec<_>>();
        let high = close.iter().map(|value| value + 1.0).collect::<Vec<_>>();
        let low = close.iter().map(|value| value - 1.0).collect::<Vec<_>>();
        let input = IndicatorInput {
            times: &times,
            open: &close,
            high: &high,
            low: &low,
            close: &close,
            volume: &[],
        };
        let mut state = IncrementalState::ema(14);

        state.rebuild_from(input, 0);
        let canonical_output = state.take_output(0);
        // EMA(14) warms up over its first 13 rows.
        assert_eq!(canonical_output.len(), rows - 13);
        state.release_transfer_capacity();
        // Retained bytes scale with 1,024-row checkpoints, not rows.
        assert!(state.runtime_bytes() < 64 * 1024);
        assert!(
            state.runtime_bytes()
                <= 2 * rows.div_ceil(CHECKPOINT_INTERVAL)
                    * std::mem::size_of::<Checkpoint<EmaState>>()
        );
        assert_eq!(state.transfer_capacity_bytes(), 0);

        state.rebuild_from(input, rows - 1);
        assert_eq!(state.last_work_rows(), 1);
        state.release_transfer_capacity();

        state.rebuild_from(input, rows / 2);
        assert!(state.last_work_rows() >= rows / 2);
        assert!(state.last_work_rows() < rows / 2 + CHECKPOINT_INTERVAL);
    }

    fn all_test_states() -> Vec<(TestKind, IncrementalState)> {
        vec![
            (TestKind::Sma, IncrementalState::sma(5)),
            (TestKind::Ema, IncrementalState::ema(5)),
            (TestKind::Volume, IncrementalState::volume(5, false)),
        ]
    }
}
