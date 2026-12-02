// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Devraj Mahar (Aeris Terminal). Additional terms apply; see NOTICE.

//! Pure, allocation-contained technical indicators.
//!
//! The indicator layer deliberately knows nothing about charts, panes, WebAssembly, or
//! rendering. It consumes a close/value slice and returns a derived value column that the
//! headless engine can install as an ordinary series. `None` represents the warm-up window.

pub mod session_studies;
pub mod structure_studies;
pub mod study_annotations;
pub mod volume_profile;

pub use session_studies::{
    PreviousPeriod, SessionSource, SessionStudy, SessionStudyPoint, SessionStudyState,
    session_study,
};
pub use structure_studies::{
    StructureStudy, StructureStudyKind, StructureStudyResult, structure_study,
};
pub use study_annotations::{SessionSpan, StudyAnnotations, StudyMarker, StudyMarkerKind};

use std::{collections::VecDeque, num::NonZeroUsize, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BollingerPoint {
    pub middle: Option<f64>,
    pub upper: Option<f64>,
    pub lower: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DonchianPoint {
    pub upper: Option<f64>,
    pub middle: Option<f64>,
    pub lower: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeltnerPoint {
    pub upper: Option<f64>,
    pub middle: Option<f64>,
    pub lower: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdxDmiPoint {
    pub plus_di: Option<f64>,
    pub minus_di: Option<f64>,
    pub adx: Option<f64>,
}

/// Pivot-point formula families supported by the built-in daily level study.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PivotKind {
    #[default]
    Standard,
    Fibonacci,
    Camarilla,
    Woodie,
    DeMark,
}

/// Previous-session pivot levels aligned to the first row of the next UTC day.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PivotPoint {
    pub pivot: Option<f64>,
    pub resistance_1: Option<f64>,
    pub support_1: Option<f64>,
    pub resistance_2: Option<f64>,
    pub support_2: Option<f64>,
}

/// Compute daily pivot levels without looking ahead into the current UTC session.
///
/// The first session has no prior completed range and therefore emits `None`. Every later
/// session receives the immediately preceding session's OHLC-derived levels at its first row;
/// values remain constant until the next UTC day. The five outputs are pivot, R1, S1, R2, S2.
pub fn pivot_points(
    times: &[i64],
    opens: &[f64],
    highs: &[f64],
    lows: &[f64],
    closes: &[f64],
    kind: PivotKind,
) -> Vec<PivotPoint> {
    let n = times
        .len()
        .min(opens.len())
        .min(highs.len())
        .min(lows.len())
        .min(closes.len());
    let mut state = PivotState::default();
    (0..n)
        .map(|row| {
            pivot_step(
                &mut state,
                times[row],
                [opens[row], highs[row], lows[row], closes[row]],
                kind,
            )
        })
        .collect()
}

/// The current UTC day's running OHLC and the last completed day that had a valid bar.
#[derive(Clone, Copy, Debug, Default)]
struct PivotState {
    day: Option<i64>,
    current: Option<Session>,
    previous: Option<Session>,
}

fn pivot_step(state: &mut PivotState, time: i64, bar: [f64; 4], kind: PivotKind) -> PivotPoint {
    let [open, high, low, close] = bar;
    let day = time.div_euclid(86_400);
    if state.day != Some(day) {
        if let Some(session) = state.current.take() {
            state.previous = Some(session);
        }
        state.day = Some(day);
    }
    if !valid_bar(high, low, close) || !open.is_finite() {
        return PivotPoint::default();
    }
    if let Some(session) = state.current.as_mut() {
        session.high = session.high.max(high);
        session.low = session.low.min(low);
        session.close = close;
    } else {
        state.current = Some(Session {
            open,
            high,
            low,
            close,
        });
    }
    state
        .previous
        .map_or_else(PivotPoint::default, |session| pivot_levels(session, kind))
}

#[derive(Clone, Copy, Debug)]
struct Session {
    open: f64,
    high: f64,
    low: f64,
    close: f64,
}

fn pivot_levels(session: Session, kind: PivotKind) -> PivotPoint {
    let range = session.high - session.low;
    let (pivot, r1, s1, r2, s2) = match kind {
        PivotKind::Standard => {
            let pivot = (session.high + session.low + session.close) / 3.0;
            (
                pivot,
                2.0 * pivot - session.low,
                2.0 * pivot - session.high,
                pivot + range,
                pivot - range,
            )
        }
        PivotKind::Fibonacci => {
            let pivot = (session.high + session.low + session.close) / 3.0;
            (
                pivot,
                pivot + range * 0.382,
                pivot - range * 0.382,
                pivot + range * 0.618,
                pivot - range * 0.618,
            )
        }
        PivotKind::Camarilla => (
            session.close,
            session.close + range * 1.1 / 12.0,
            session.close - range * 1.1 / 12.0,
            session.close + range * 1.1 / 6.0,
            session.close - range * 1.1 / 6.0,
        ),
        PivotKind::Woodie => {
            let pivot = (session.high + session.low + 2.0 * session.close) / 4.0;
            (
                pivot,
                2.0 * pivot - session.low,
                2.0 * pivot - session.high,
                pivot + range,
                pivot - range,
            )
        }
        PivotKind::DeMark => {
            let weighted = if session.close < session.open {
                session.high + 2.0 * session.low + session.close
            } else if session.close > session.open {
                2.0 * session.high + session.low + session.close
            } else {
                session.high + session.low + 2.0 * session.close
            };
            let pivot = weighted / 4.0;
            (
                pivot,
                weighted / 2.0 - session.low,
                weighted / 2.0 - session.high,
                pivot + range,
                pivot - range,
            )
        }
    };
    PivotPoint {
        pivot: Some(pivot),
        resistance_1: Some(r1),
        support_1: Some(s1),
        resistance_2: Some(r2),
        support_2: Some(s2),
    }
}

/// Parabolic SAR with the conventional 0.02 acceleration start/increment and 0.20 cap.
pub fn parabolic_sar(highs: &[f64], lows: &[f64]) -> Vec<Option<f64>> {
    parabolic_sar_with_params(highs, lows, 0.02, 0.02, 0.20)
}

/// Parabolic SAR with configurable acceleration `start`, `increment`, and `max` cap.
pub fn parabolic_sar_with_params(
    highs: &[f64],
    lows: &[f64],
    start: f64,
    increment: f64,
    max: f64,
) -> Vec<Option<f64>> {
    let n = highs.len().min(lows.len());
    let mut out = vec![None; n];
    if !start.is_finite()
        || !increment.is_finite()
        || !max.is_finite()
        || start <= 0.0
        || increment < 0.0
        || max < start
    {
        return out;
    }
    let mut state = ParabolicSarState::default();
    for row in 0..n {
        if valid_range(highs[row], lows[row]) {
            out[row] = Some(parabolic_sar_step(
                &mut state, highs[row], lows[row], start, increment, max,
            ));
        }
    }
    out
}

/// SuperTrend line using Wilder ATR and a midpoint-based volatility multiplier.
pub fn supertrend(
    highs: &[f64],
    lows: &[f64],
    closes: &[f64],
    period: usize,
    multiplier: f64,
) -> Vec<Option<f64>> {
    let n = highs.len().min(lows.len()).min(closes.len());
    let mut out = vec![None; n];
    if period == 0 {
        return out;
    }
    let mut state = SuperTrendState::default();
    for row in 0..n {
        if !valid_bar(highs[row], lows[row], closes[row]) {
            continue;
        }
        out[row] = supertrend_step(
            &mut state,
            DirectionalSample {
                high: highs[row],
                low: lows[row],
                close: closes[row],
            },
            period,
            multiplier,
        );
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IchimokuPoint {
    pub conversion: Option<f64>,
    pub base: Option<f64>,
    pub leading_a: Option<f64>,
    pub leading_b: Option<f64>,
    pub lagging: Option<f64>,
}

/// Ichimoku cloud with the conventional 9/26/52 periods. Values are aligned to the source row;
/// the engine applies horizontal bar displacement (+26 Kumo / -26 Chikou) during frame & hit build.
pub fn ichimoku(highs: &[f64], lows: &[f64], closes: &[f64]) -> Vec<IchimokuPoint> {
    ichimoku_with_periods(highs, lows, closes, 9, 26, 52)
}

/// Ichimoku cloud with configurable conversion (Tenkan), base (Kijun), and span B periods.
pub fn ichimoku_with_periods(
    highs: &[f64],
    lows: &[f64],
    closes: &[f64],
    conversion_period: usize,
    base_period: usize,
    span_b_period: usize,
) -> Vec<IchimokuPoint> {
    let n = highs.len().min(lows.len()).min(closes.len());
    if conversion_period == 0 || base_period == 0 || span_b_period == 0 {
        return vec![
            IchimokuPoint {
                conversion: None,
                base: None,
                leading_a: None,
                leading_b: None,
                lagging: None,
            };
            n
        ];
    }
    (0..n)
        .map(|row| {
            ichimoku_at(
                highs,
                lows,
                closes,
                row,
                conversion_period,
                base_period,
                span_b_period,
            )
        })
        .collect()
}

fn ichimoku_at(
    highs: &[f64],
    lows: &[f64],
    closes: &[f64],
    row: usize,
    conversion_period: usize,
    base_period: usize,
    span_b_period: usize,
) -> IchimokuPoint {
    let conversion = rolling_midpoint(highs, lows, row, conversion_period);
    let base = rolling_midpoint(highs, lows, row, base_period);
    let leading_b = rolling_midpoint(highs, lows, row, span_b_period);
    let leading_a = conversion
        .zip(base)
        .map(|(conversion, base)| (conversion + base) * 0.5);
    IchimokuPoint {
        conversion,
        base,
        leading_a,
        leading_b,
        lagging: closes.get(row).copied(),
    }
}

#[cfg(test)]
mod volume_reference_tests {
    use super::*;

    #[test]
    fn relative_volume_excludes_current_bar_from_baseline() {
        assert_eq!(
            relative_volume(&[10.0, 20.0, 30.0, 40.0], 2),
            vec![None, None, Some(2.0), Some(1.6)]
        );
        let zero_baseline = relative_volume(&[0.0, 0.0, 5.0], 2);
        assert_eq!(zero_baseline[..2], [None; 2]);
        assert!(zero_baseline[2].unwrap().is_nan());
    }

    #[test]
    fn parabolic_sar_and_ichimoku_custom_parameters_match_incremental() {
        let n = 40usize;
        let times: Vec<i64> = (0..n).map(|i| 1_700_000_000 + i as i64 * 60).collect();
        let closes: Vec<f64> = (0..n)
            .map(|i| 100.0 + (i as f64 * 0.25).sin() * 8.0 + i as f64 * 0.2)
            .collect();
        let highs: Vec<f64> = closes.iter().map(|c| c + 2.0).collect();
        let lows: Vec<f64> = closes.iter().map(|c| c - 2.0).collect();
        let input = IndicatorInput {
            times: &times,
            open: &closes,
            high: &highs,
            low: &lows,
            close: &closes,
            volume: &[],
        };

        let batch_sar = parabolic_sar_with_params(&highs, &lows, 0.01, 0.03, 0.15);
        let mut inc_sar = IncrementalState::parabolic_sar_with_params(0.01, 0.03, 0.15);
        inc_sar.rebuild_from(input, 0);
        for (i, expected) in batch_sar.iter().enumerate() {
            assert_eq!(inc_sar.output(0)[i], expected.unwrap());
        }

        let batch_ichi = ichimoku_with_periods(&highs, &lows, &closes, 5, 10, 20);
        let mut inc_ichi = IncrementalState::ichimoku_with_periods(5, 10, 20);
        inc_ichi.rebuild_from(input, 0);
        assert_eq!(inc_ichi.output_from(0), 4);
        assert_eq!(inc_ichi.output_from(1), 9);
        assert_eq!(inc_ichi.output_from(2), 9);
        assert_eq!(inc_ichi.output_from(3), 19);
        assert_eq!(inc_ichi.output_from(4), 0);
        for (row, point) in batch_ichi.iter().enumerate().take(n).skip(19) {
            assert_eq!(inc_ichi.output(3)[row - 19], point.leading_b.unwrap());
        }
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
}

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

/// Volume-weighted moving average. Missing volume rows use unit weight; nonpositive volume
/// contributes zero, and an all-zero window falls back to its simple average.
pub fn vwma(values: &[f64], volumes: &[f64], period: usize) -> Vec<Option<f64>> {
    if period == 0 {
        return vec![None; values.len()];
    }
    let mut out = vec![None; values.len()];
    for (row, output) in out.iter_mut().enumerate().skip(period.saturating_sub(1)) {
        *output = vwma_at(values, volumes, row, period);
    }
    out
}

/// Donchian channel: rolling high, midpoint, and rolling low over the high/low columns.
pub fn donchian(high: &[f64], low: &[f64], period: usize) -> Vec<DonchianPoint> {
    let length = high.len().min(low.len());
    let mut out = vec![
        DonchianPoint {
            upper: None,
            middle: None,
            lower: None,
        };
        length
    ];
    if period == 0 {
        return out;
    }
    for (row, output) in out.iter_mut().enumerate().skip(period.saturating_sub(1)) {
        let (upper, middle, lower) = donchian_at(high, low, row, period);
        *output = DonchianPoint {
            upper: Some(upper),
            middle: Some(middle),
            lower: Some(lower),
        };
    }
    out
}

/// Upper, middle and lower channel over the `period` rows ending at `row`; NaN while the window
/// contains whitespace.
fn donchian_at(high: &[f64], low: &[f64], row: usize, period: usize) -> (f64, f64, f64) {
    let start = row + 1 - period;
    if !(start..=row).all(|index| valid_range(high[index], low[index])) {
        return (f64::NAN, f64::NAN, f64::NAN);
    }
    let upper = high[start..=row]
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    let lower = low[start..=row]
        .iter()
        .copied()
        .fold(f64::INFINITY, f64::min);
    (upper, (upper + lower) * 0.5, lower)
}

/// Keltner channel using an EMA center and Wilder ATR envelope.
pub fn keltner(
    highs: &[f64],
    lows: &[f64],
    closes: &[f64],
    period: usize,
    multiplier: f64,
) -> Vec<KeltnerPoint> {
    let n = highs.len().min(lows.len()).min(closes.len());
    let mut out = vec![
        KeltnerPoint {
            upper: None,
            middle: None,
            lower: None,
        };
        n
    ];
    if period == 0 {
        return out;
    }
    let mut state = KeltnerState::default();
    for row in 0..n {
        out[row] = keltner_step(
            &mut state,
            AtrSample {
                high: highs[row],
                low: lows[row],
                close: closes[row],
            },
            period,
            multiplier,
        );
    }
    out
}

/// Wilder's directional movement index and ADX. The first directional values are available after
/// `period` price changes; ADX is seeded after a further `period - 1` DX values.
pub fn adx_dmi(highs: &[f64], lows: &[f64], closes: &[f64], period: usize) -> Vec<AdxDmiPoint> {
    let n = highs.len().min(lows.len()).min(closes.len());
    let mut out = vec![
        AdxDmiPoint {
            plus_di: None,
            minus_di: None,
            adx: None,
        };
        n
    ];
    if period == 0 {
        return out;
    }
    let mut state = AdxDmiState::default();
    for row in 0..n {
        if valid_bar(highs[row], lows[row], closes[row]) {
            out[row] = adx_dmi_step(
                &mut state,
                DirectionalSample {
                    high: highs[row],
                    low: lows[row],
                    close: closes[row],
                },
                period,
            );
        }
    }
    out
}

/// Commodity Channel Index using the typical price and a rolling mean deviation.
/// The conventional constant is 0.015; a zero-deviation window emits zero rather than NaN.
pub fn cci(highs: &[f64], lows: &[f64], closes: &[f64], period: usize) -> Vec<Option<f64>> {
    let n = highs.len().min(lows.len()).min(closes.len());
    let mut out = vec![None; n];
    if period == 0 {
        return out;
    }
    for (row, output) in out.iter_mut().enumerate().skip(period.saturating_sub(1)) {
        *output = Some(cci_at(highs, lows, closes, row, period));
    }
    out
}

/// CCI of the `period` rows ending at `row`, with the mean deviation measured from that window's
/// own mean; NaN while the window contains whitespace.
fn cci_at(highs: &[f64], lows: &[f64], closes: &[f64], row: usize, period: usize) -> f64 {
    let start = row + 1 - period;
    let typical = |index: usize| (highs[index] + lows[index] + closes[index]) / 3.0;
    if !(start..=row).all(|index| valid_bar(highs[index], lows[index], closes[index])) {
        return f64::NAN;
    }
    let mean = (start..=row).map(typical).sum::<f64>() / period as f64;
    let mean_deviation = (start..=row)
        .map(|index| (typical(index) - mean).abs())
        .sum::<f64>()
        / period as f64;
    if mean_deviation > 0.0 {
        (typical(row) - mean) / (0.015 * mean_deviation)
    } else {
        0.0
    }
}

/// Stochastic RSI: normalize Wilder RSI within a rolling RSI range.
/// The first value is available after both the RSI and stochastic windows warm up.
pub fn stochastic_rsi(
    values: &[f64],
    rsi_period: usize,
    stochastic_period: usize,
) -> Vec<Option<f64>> {
    let mut state = StochasticRsiState::default();
    values
        .iter()
        .map(|&value| stochastic_rsi_step(&mut state, value, rsi_period, stochastic_period))
        .collect()
}

/// Wilder RSI state plus the latest `stochastic_period` RSI values. Whitespace produces no RSI
/// value, so the range window spans gaps exactly as the RSI itself continues across them.
#[derive(Clone, Debug, Default)]
struct StochasticRsiState {
    rsi: IndexedRsiState,
    window: VecDeque<f64>,
}

fn stochastic_rsi_step(
    state: &mut StochasticRsiState,
    sample: f64,
    rsi_period: usize,
    stochastic_period: usize,
) -> Option<f64> {
    if rsi_period == 0 || stochastic_period == 0 {
        return None;
    }
    let current = indexed_rsi_step(&mut state.rsi, sample, rsi_period)?;
    state.window.push_back(current);
    if state.window.len() > stochastic_period {
        state.window.pop_front();
    }
    if state.window.len() < stochastic_period {
        return None;
    }
    let low = state.window.iter().copied().fold(f64::INFINITY, f64::min);
    let high = state
        .window
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    Some(if high > low {
        100.0 * (current - low) / (high - low)
    } else {
        0.0
    })
}

fn vwma_at(values: &[f64], volumes: &[f64], row: usize, period: usize) -> Option<f64> {
    if period == 0 || row.saturating_add(1) < period {
        return None;
    }
    let start = row + 1 - period;
    let mut weighted_sum = 0.0;
    let mut volume_sum = 0.0;
    let mut simple_sum = 0.0;
    for (index, &value) in values.iter().enumerate().take(row + 1).skip(start) {
        let volume = volumes.get(index).copied().unwrap_or(1.0).max(0.0);
        weighted_sum += value * volume;
        volume_sum += volume;
        simple_sum += value;
    }
    Some(if volume_sum > 0.0 {
        weighted_sum / volume_sum
    } else {
        simple_sum / period as f64
    })
}

/// Bollinger Bands using a simple moving-average center and population standard deviation.
pub fn bollinger(values: &[f64], period: usize, deviation: f64) -> Vec<BollingerPoint> {
    if period == 0 {
        return vec![
            BollingerPoint {
                middle: None,
                upper: None,
                lower: None
            };
            values.len()
        ];
    }
    let mut out = vec![
        BollingerPoint {
            middle: None,
            upper: None,
            lower: None
        };
        values.len()
    ];
    let factor = deviation.max(0.0);
    for i in period.saturating_sub(1)..values.len() {
        let window = &values[i + 1 - period..=i];
        let mean = window.iter().sum::<f64>() / period as f64;
        let variance = window.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / period as f64;
        let spread = variance.sqrt() * factor;
        out[i] = BollingerPoint {
            middle: Some(mean),
            upper: Some(mean + spread),
            lower: Some(mean - spread),
        };
    }
    out
}

/// Wilder's RSI over close values. The first value lands at index `period` (RSI consumes
/// `period` price changes); the warm-up window is `None`. Flat averages report 50, a
/// zero-loss run 100.
pub fn rsi(values: &[f64], period: usize) -> Vec<Option<f64>> {
    let n = values.len();
    let mut out = vec![None; n];
    if period == 0 || n <= period {
        return out;
    }
    let mut state = IndexedRsiState::default();
    for (row, &value) in values.iter().enumerate() {
        out[row] = indexed_rsi_step(&mut state, value, period);
    }
    out
}

fn rsi_value(avg_gain: f64, avg_loss: f64) -> f64 {
    if avg_loss == 0.0 {
        return if avg_gain == 0.0 { 50.0 } else { 100.0 };
    }
    100.0 - 100.0 / (1.0 + avg_gain / avg_loss)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MacdPoint {
    pub macd: Option<f64>,
    pub signal: Option<f64>,
    pub histogram: Option<f64>,
}

/// MACD: `ema(fast) - ema(slow)`; the signal line is an EMA of the macd line over `signal`
/// periods (seeded with the SMA of the first `signal` available macd values, like the plain
/// `ema` seed); the histogram is `macd - signal`.
pub fn macd(values: &[f64], fast: usize, slow: usize, signal: usize) -> Vec<MacdPoint> {
    let n = values.len();
    let mut out = vec![
        MacdPoint {
            macd: None,
            signal: None,
            histogram: None
        };
        n
    ];
    if fast == 0 || slow == 0 || signal == 0 {
        return out;
    }
    let mut state = MacdState::default();
    for i in 0..n {
        out[i] = macd_step(&mut state, values[i], fast, slow, signal);
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StochasticPoint {
    pub k: Option<f64>,
    pub d: Option<f64>,
}

// Keep the last k valid bars' extrema, not the last k physical rows' extrema. In a
// flat window after whitespace, the compacted series can have already computed a
// different %K from windows that spanned the gap. Monotone queues make the carry
// update amortized O(1) per valid bar, including across arbitrarily long gaps.
#[derive(Clone, Debug, Default)]
struct StochasticCarry {
    previous_k: f64,
    valid_count: usize,
    highs: std::collections::VecDeque<(usize, f64)>,
    lows: std::collections::VecDeque<(usize, f64)>,
}

impl StochasticCarry {
    fn advance(&mut self, high: f64, low: f64, close: f64, period: usize) -> f64 {
        self.valid_count += 1;
        let index = self.valid_count;
        while self.highs.back().is_some_and(|&(_, value)| value <= high) {
            self.highs.pop_back();
        }
        self.highs.push_back((index, high));
        while self.lows.back().is_some_and(|&(_, value)| value >= low) {
            self.lows.pop_back();
        }
        self.lows.push_back((index, low));
        let oldest = index.saturating_sub(period);
        while self.highs.front().is_some_and(|&(row, _)| row <= oldest) {
            self.highs.pop_front();
        }
        while self.lows.front().is_some_and(|&(row, _)| row <= oldest) {
            self.lows.pop_front();
        }
        if index >= period {
            let hh = self.highs.front().unwrap().1;
            let ll = self.lows.front().unwrap().1;
            self.previous_k = if hh > ll {
                100.0 * (close - ll) / (hh - ll)
            } else if index == period {
                50.0
            } else {
                self.previous_k
            };
        }
        self.previous_k
    }

    fn bytes(&self) -> usize {
        (self.highs.capacity() + self.lows.capacity()) * std::mem::size_of::<(usize, f64)>()
    }
}

/// Stochastic %K = `100 * (C - LL(k)) / (HH(k) - LL(k))`, %D = SMA(%K, d). A zero-range
/// window carries the previous %K (50 for the first), matching the reference's flat-window
/// behavior. Columns are parallel high/low/close slices.
pub fn stochastic(
    highs: &[f64],
    lows: &[f64],
    closes: &[f64],
    k_period: usize,
    d_period: usize,
) -> Vec<StochasticPoint> {
    let n = closes.len().min(highs.len()).min(lows.len());
    let mut out = vec![StochasticPoint { k: None, d: None }; n];
    if k_period == 0 || d_period == 0 {
        return out;
    }
    let mut raw_k = vec![None; n];
    let mut carry = StochasticCarry::default();
    for i in 0..n {
        if valid_bar(highs[i], lows[i], closes[i]) {
            carry.advance(highs[i], lows[i], closes[i], k_period);
        }
        if i + 1 < k_period {
            continue;
        }
        if !(i + 1 - k_period..=i).all(|row| valid_bar(highs[row], lows[row], closes[row])) {
            raw_k[i] = Some(f64::NAN);
            continue;
        }
        raw_k[i] = Some(carry.previous_k);
    }
    for i in 0..n {
        // %D is the simple mean of the trailing `d_period` %K values, valid once that window
        // sits fully inside the computed %K range (i >= k_period + d_period - 2).
        let d = if i + 1 >= k_period + d_period - 1 {
            let window = &raw_k[i + 1 - d_period..=i];
            Some(window.iter().map(|k| k.unwrap_or(0.0)).sum::<f64>() / d_period as f64)
        } else {
            None
        };
        out[i] = StochasticPoint { k: raw_k[i], d };
    }
    out
}

/// Wilder's ATR: TR = `max(H-L, |H-prevC|, |L-prevC|)`, seeded with the SMA of the first
/// `period` TRs (first value at index `period`), then Wilder-smoothed.
pub fn atr(highs: &[f64], lows: &[f64], closes: &[f64], period: usize) -> Vec<Option<f64>> {
    let n = closes.len().min(highs.len()).min(lows.len());
    let mut out = vec![None; n];
    if period == 0 || n <= period {
        return out;
    }
    let mut state = AtrState::default();
    for (i, slot) in out.iter_mut().enumerate() {
        if valid_bar(highs[i], lows[i], closes[i]) {
            *slot = atr_step(
                &mut state,
                AtrSample {
                    high: highs[i],
                    low: lows[i],
                    close: closes[i],
                },
                period,
            );
        }
    }
    out
}

/// Session-anchored VWAP of the typical price `(H+L+C)/3`, resetting cumulative sums at each
/// UTC day boundary (`times` are Unix seconds). `volumes` is a parallel column; an empty
/// slice (or a zero-volume bar) falls back to unit weight.
pub fn vwap(
    times: &[i64],
    highs: &[f64],
    lows: &[f64],
    closes: &[f64],
    volumes: &[f64],
) -> Vec<Option<f64>> {
    let n = closes
        .len()
        .min(highs.len())
        .min(lows.len())
        .min(times.len());
    let mut out = vec![None; n];
    let mut state = VwapState::default();
    for i in 0..n {
        out[i] = Some(vwap_step(
            &mut state,
            VwapSample {
                time_unix_seconds: times[i],
                high: highs[i],
                low: lows[i],
                close: closes[i],
                volume: volumes.get(i).copied(),
            },
        ));
    }
    out
}

/// On-balance volume, seeded at zero and accumulated using each bar's volume according to the
/// close-to-close direction. Non-positive volumes contribute zero so malformed provider values
/// cannot invert the direction signal.
pub fn obv(closes: &[f64], volumes: &[f64]) -> Vec<Option<f64>> {
    let n = closes.len().min(volumes.len());
    let mut out = vec![None; n];
    if n == 0 {
        return out;
    }
    let mut state = CumulativeCloseVolumeState::default();
    for (row, slot) in out.iter_mut().enumerate() {
        *slot = Some(obv_step(&mut state, closes[row], volumes[row]));
    }
    out
}

/// Current non-negative volume divided by the mean of the previous `period` bars.
pub fn relative_volume(volumes: &[f64], period: usize) -> Vec<Option<f64>> {
    let mut out = vec![None; volumes.len()];
    if period == 0 {
        return out;
    }
    for row in period..volumes.len() {
        if !volumes[row - period..=row].iter().all(|v| v.is_finite()) {
            out[row] = Some(f64::NAN);
            continue;
        }
        let sum = volumes[row - period..row]
            .iter()
            .map(|volume| volume.max(0.0))
            .sum::<f64>();
        out[row] = Some(if sum > 0.0 {
            volumes[row].max(0.0) * period as f64 / sum
        } else {
            f64::NAN
        });
    }
    out
}

/// Chaikin money flow over a rolling window. Each bar contributes its close location value times
/// non-negative volume; zero-volume windows return zero rather than a fictitious flow signal.
pub fn cmf(
    highs: &[f64],
    lows: &[f64],
    closes: &[f64],
    volumes: &[f64],
    period: usize,
) -> Vec<Option<f64>> {
    let n = highs
        .len()
        .min(lows.len())
        .min(closes.len())
        .min(volumes.len());
    let mut out = vec![None; n];
    if period == 0 {
        return out;
    }
    for (row, slot) in out.iter_mut().enumerate().skip(period.saturating_sub(1)) {
        *slot = Some(cmf_at(highs, lows, closes, volumes, row, period));
    }
    out
}

fn cmf_at(
    highs: &[f64],
    lows: &[f64],
    closes: &[f64],
    volumes: &[f64],
    row: usize,
    period: usize,
) -> f64 {
    let start = row + 1 - period;
    if !(start..=row).all(|index| valid_bar(highs[index], lows[index], closes[index])) {
        return f64::NAN;
    }
    let mut flow = 0.0;
    let mut volume = 0.0;
    for index in start..=row {
        let bar_volume = volumes[index].max(0.0);
        let range = highs[index] - lows[index];
        let location = if range != 0.0 {
            ((closes[index] - lows[index]) - (highs[index] - closes[index])) / range
        } else {
            0.0
        };
        flow += location * bar_volume;
        volume += bar_volume;
    }
    if volume > 0.0 { flow / volume } else { 0.0 }
}

/// Money flow index over a rolling window, using typical price and non-negative volume. The first
/// comparable window begins after `period` direction observations; a flat or zero-flow window is
/// neutral at 50.
pub fn mfi(
    highs: &[f64],
    lows: &[f64],
    closes: &[f64],
    volumes: &[f64],
    period: usize,
) -> Vec<Option<f64>> {
    let n = highs
        .len()
        .min(lows.len())
        .min(closes.len())
        .min(volumes.len());
    let mut out = vec![None; n];
    if period == 0 || n <= period {
        return out;
    }
    let mut state = MfiState::default();
    for (row, slot) in out.iter_mut().enumerate() {
        let window_reference = mfi_advance(&mut state, highs, lows, closes, row, period);
        if row >= period {
            *slot = Some(mfi_at(
                highs,
                lows,
                closes,
                volumes,
                row,
                period,
                window_reference,
            ));
        }
    }
    out
}

/// The typical price of the latest valid bar before each of the last `period` rows. The first
/// entry is the reference the window's oldest bar is compared with, which may lie before any
/// length of whitespace.
#[derive(Clone, Debug, Default)]
struct MfiState {
    last_valid: Option<f64>,
    references: VecDeque<Option<f64>>,
}

fn mfi_typical(highs: &[f64], lows: &[f64], closes: &[f64], row: usize) -> f64 {
    (highs[row] + lows[row] + closes[row]) / 3.0
}

/// Advances to `row` and returns the reference for the window of `period` rows ending there.
fn mfi_advance(
    state: &mut MfiState,
    highs: &[f64],
    lows: &[f64],
    closes: &[f64],
    row: usize,
    period: usize,
) -> Option<f64> {
    state.references.push_back(state.last_valid);
    if state.references.len() > period {
        state.references.pop_front();
    }
    if valid_bar(highs[row], lows[row], closes[row]) {
        state.last_valid = Some(mfi_typical(highs, lows, closes, row));
    }
    state.references.front().copied().flatten()
}

fn mfi_at(
    highs: &[f64],
    lows: &[f64],
    closes: &[f64],
    volumes: &[f64],
    row: usize,
    period: usize,
    window_reference: Option<f64>,
) -> f64 {
    let start = row + 1 - period;
    let Some(mut previous) = window_reference else {
        return f64::NAN;
    };
    if !(start..=row).all(|index| valid_bar(highs[index], lows[index], closes[index])) {
        return f64::NAN;
    }
    let mut positive = 0.0;
    let mut negative = 0.0;
    for (index, &bar_volume) in volumes.iter().enumerate().take(row + 1).skip(start) {
        let typical = mfi_typical(highs, lows, closes, index);
        let flow = typical * bar_volume.max(0.0);
        if typical > previous {
            positive += flow;
        } else if typical < previous {
            negative += flow;
        }
        previous = typical;
    }
    if negative == 0.0 {
        if positive == 0.0 { 50.0 } else { 100.0 }
    } else {
        100.0 - 100.0 / (1.0 + positive / negative)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VwapReset {
    Session,
    Weekly,
    Monthly,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VwapBandsPoint {
    pub basis: Option<f64>,
    pub standard_upper: Option<f64>,
    pub standard_lower: Option<f64>,
    pub percent_upper: Option<f64>,
    pub percent_lower: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VwapBandsOptions {
    pub reset: VwapReset,
    pub standard_deviation: f64,
    pub percent: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SqueezeMomentumPoint {
    pub momentum: Option<f64>,
    pub squeeze_on: Option<bool>,
}

/// Minimum contiguous bar count required to evaluate Squeeze Momentum at a row.
fn squeeze_window_width(bb_period: usize, kc_period: usize) -> usize {
    bb_period
        .max(kc_period.saturating_mul(2).saturating_sub(1))
        .max(kc_period.saturating_add(1))
}

#[derive(Clone, Copy)]
struct SqueezeParams {
    bb_period: usize,
    bb_mult: f64,
    kc_period: usize,
    kc_mult: f64,
}

/// Evaluate TTM Squeeze Momentum at `row` using Bollinger Bands (population stdev) vs Keltner
/// Channels (SMA close ± SMA true range × `kc_mult`) and OLS linear-regression momentum.
fn squeeze_momentum_at(
    highs: &[f64],
    lows: &[f64],
    closes: &[f64],
    row: usize,
    params: SqueezeParams,
) -> (f64, u8) {
    let SqueezeParams {
        bb_period,
        bb_mult,
        kc_period,
        kc_mult,
    } = params;
    let width = squeeze_window_width(bb_period, kc_period);
    if bb_period == 0 || kc_period == 0 || row + 1 < width {
        return (f64::NAN, 0);
    }
    let window_start = row + 1 - width;
    if !(window_start..=row).all(|index| valid_bar(highs[index], lows[index], closes[index])) {
        return (f64::NAN, 0);
    }

    // Bollinger Bands over the trailing `bb_period` closes.
    let bb_start = row + 1 - bb_period;
    let bb_slice = &closes[bb_start..=row];
    let bb_mean = bb_slice.iter().sum::<f64>() / bb_period as f64;
    let bb_var = bb_slice
        .iter()
        .map(|value| (value - bb_mean).powi(2))
        .sum::<f64>()
        / bb_period as f64;
    let bb_spread = bb_var.sqrt() * bb_mult.max(0.0);
    let upper_bb = bb_mean + bb_spread;
    let lower_bb = bb_mean - bb_spread;

    // Keltner Channel over the trailing `kc_period` bars using SMA(close) and SMA(TR).
    let kc_start = row + 1 - kc_period;
    let kc_mean = closes[kc_start..=row].iter().sum::<f64>() / kc_period as f64;
    let mut tr_sum = 0.0;
    for index in kc_start..=row {
        let prev_close = closes[index - 1];
        let tr = (highs[index] - lows[index])
            .max((highs[index] - prev_close).abs())
            .max((lows[index] - prev_close).abs());
        tr_sum += tr;
    }
    let kc_spread = (tr_sum / kc_period as f64) * kc_mult.max(0.0);
    let upper_kc = kc_mean + kc_spread;
    let lower_kc = kc_mean - kc_spread;
    let squeeze_on = lower_bb > lower_kc && upper_bb < upper_kc;

    // Momentum = OLS linear regression endpoint over the trailing `kc_period` delta values, where
    // delta[j] = close[j] - avg(avg(highest(high, kc), lowest(low, kc)), sma(close, kc)).
    let m = kc_period;
    let m_f = m as f64;
    let first_j = row + 1 - m;
    let mut close_sum = closes[first_j + 1 - m..=first_j].iter().sum::<f64>();
    let mut sum_y = 0.0;
    let mut cov_xy = 0.0;
    let mean_x = (m - 1) as f64 * 0.5;
    for offset in 0..m {
        let j = first_j + offset;
        let sub_start = j + 1 - m;
        if offset > 0 {
            close_sum += closes[j] - closes[sub_start - 1];
        }
        let mut hh = f64::NEG_INFINITY;
        let mut ll = f64::INFINITY;
        for index in sub_start..=j {
            hh = hh.max(highs[index]);
            ll = ll.min(lows[index]);
        }
        let mid_hl = (hh + ll) * 0.5;
        let sma_c = close_sum / m_f;
        let delta = closes[j] - (mid_hl + sma_c) * 0.5;
        sum_y += delta;
        cov_xy += (offset as f64 - mean_x) * delta;
    }
    let momentum = if m == 1 {
        sum_y
    } else {
        let mean_y = sum_y / m_f;
        let var_x = m_f * (m_f * m_f - 1.0) / 12.0;
        mean_y + (cov_xy / var_x) * mean_x
    };
    let flag = if squeeze_on { 1 } else { 2 };
    (momentum, flag)
}

/// Squeeze Momentum (TTM Squeeze): linear-regression momentum histogram paired with a Bollinger
/// inside Keltner volatility-compression state.
pub fn squeeze_momentum(
    highs: &[f64],
    lows: &[f64],
    closes: &[f64],
    bb_period: usize,
    bb_mult: f64,
    kc_period: usize,
    kc_mult: f64,
) -> Vec<SqueezeMomentumPoint> {
    let n = highs.len().min(lows.len()).min(closes.len());
    let mut out = vec![SqueezeMomentumPoint::default(); n];
    if bb_period == 0 || kc_period == 0 {
        return out;
    }
    let width = squeeze_window_width(bb_period, kc_period);
    let params = SqueezeParams {
        bb_period,
        bb_mult,
        kc_period,
        kc_mult,
    };
    for (row, slot) in out.iter_mut().enumerate().skip(width.saturating_sub(1)) {
        let (momentum, flag) = squeeze_momentum_at(highs, lows, closes, row, params);
        *slot = SqueezeMomentumPoint {
            momentum: Some(momentum),
            squeeze_on: match flag {
                1 => Some(true),
                2 => Some(false),
                _ => None,
            },
        };
    }
    out
}

/// Time-Weighted Average Price (equal-weighted mean of typical price `(H+L+C)/3`), resetting at
/// each UTC session, week, or month boundary.
pub fn twap(
    times: &[i64],
    highs: &[f64],
    lows: &[f64],
    closes: &[f64],
    reset: VwapReset,
) -> Vec<Option<f64>> {
    let n = times
        .len()
        .min(highs.len())
        .min(lows.len())
        .min(closes.len());
    let mut out = vec![None; n];
    let mut state = TwapState::default();
    for row in 0..n {
        out[row] = twap_step(
            &mut state,
            times[row],
            highs[row],
            lows[row],
            closes[row],
            reset,
        );
    }
    out
}

/// Session/weekly/monthly VWAP with population standard-deviation and percentage bands.
pub fn vwap_bands(
    times: &[i64],
    highs: &[f64],
    lows: &[f64],
    closes: &[f64],
    volumes: &[f64],
    options: VwapBandsOptions,
) -> Vec<VwapBandsPoint> {
    let n = closes
        .len()
        .min(highs.len())
        .min(lows.len())
        .min(times.len());
    let mut out = vec![
        VwapBandsPoint {
            basis: None,
            standard_upper: None,
            standard_lower: None,
            percent_upper: None,
            percent_lower: None,
        };
        n
    ];
    let mut state = VwapBandsState::default();
    for row in 0..n {
        out[row] = vwap_bands_step(
            &mut state,
            VwapBandsSample {
                time_unix_seconds: times[row],
                high: highs[row],
                low: lows[row],
                close: closes[row],
                volume: volumes.get(row).copied(),
            },
            options.reset,
            options.standard_deviation,
            options.percent,
        );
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

    fn bytes_with(&self, extra: impl Fn(&T) -> usize) -> usize {
        self.bytes()
            + self
                .checkpoints
                .iter()
                .map(|checkpoint| extra(&checkpoint.state))
                .sum::<usize>()
            + self.tail.as_ref().map_or(0, &extra)
            + self.before_tail.as_ref().map_or(0, extra)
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

/// One indexed OHLC sample consumed by [`IncrementalAtrState`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AtrSample {
    pub high: f64,
    pub low: f64,
    pub close: f64,
}

/// Sparse incremental Wilder ATR state for host-owned indexed sources that may contain hard gaps.
///
/// `None` samples reset the previous-close/seed state and emit `None`. Historical repairs replay
/// from the nearest sparse checkpoint before `from`, while the writer is called only for the
/// requested suffix.
#[derive(Clone, Debug)]
pub struct IncrementalAtrState {
    period: NonZeroUsize,
    history: RecursiveHistory<AtrState>,
    last_work_rows: usize,
}

impl IncrementalAtrState {
    /// Creates one empty incremental ATR runtime with the supplied non-zero period.
    #[must_use]
    pub fn new(period: NonZeroUsize) -> Self {
        Self {
            period,
            history: RecursiveHistory::new(),
            last_work_rows: 0,
        }
    }

    /// Rebuilds or repairs an indexed OHLC source without requiring contiguous temporary columns.
    pub fn rebuild_from_indexed<S, W>(
        &mut self,
        len: usize,
        from: usize,
        mut sample_at: S,
        mut write: W,
    ) where
        S: FnMut(usize) -> Option<AtrSample>,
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
                Some(sample) => atr_step(&mut accumulator, sample, self.period.get()),
                None => {
                    accumulator = AtrState::default();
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

/// One indexed HLCV sample consumed by [`IncrementalVwapState`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VwapSample {
    pub time_unix_seconds: i64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    /// Missing volume follows the full-recomputation API and falls back to unit weight.
    pub volume: Option<f64>,
}

/// Sparse incremental session VWAP state for host-owned indexed sources that may contain hard gaps.
///
/// A hard gap resets cumulative session state. UTC day changes reset the session exactly as the
/// full [`vwap`] calculation does.
#[derive(Clone, Debug)]
pub struct IncrementalVwapState {
    history: RecursiveHistory<VwapState>,
    last_work_rows: usize,
}

impl IncrementalVwapState {
    /// Creates one empty incremental session VWAP runtime.
    #[must_use]
    pub fn new() -> Self {
        Self {
            history: RecursiveHistory::new(),
            last_work_rows: 0,
        }
    }

    /// Rebuilds or repairs an indexed HLCV source without requiring contiguous temporary columns.
    pub fn rebuild_from_indexed<S, W>(
        &mut self,
        len: usize,
        from: usize,
        mut sample_at: S,
        mut write: W,
    ) where
        S: FnMut(usize) -> Option<VwapSample>,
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
                Some(sample) => Some(vwap_step(&mut accumulator, sample)),
                None => {
                    accumulator = VwapState::default();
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

impl Default for IncrementalVwapState {
    fn default() -> Self {
        Self::new()
    }
}

/// Sparse incremental RSI state for host-owned indexed numeric sources that may contain hard gaps.
#[derive(Clone, Debug)]
pub struct IncrementalRsiState {
    period: NonZeroUsize,
    history: RecursiveHistory<IndexedRsiState>,
    last_work_rows: usize,
}

impl IncrementalRsiState {
    #[must_use]
    pub fn new(period: NonZeroUsize) -> Self {
        Self {
            period,
            history: RecursiveHistory::new(),
            last_work_rows: 0,
        }
    }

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
                Some(sample) => indexed_rsi_step(&mut accumulator, sample, self.period.get()),
                None => {
                    accumulator = IndexedRsiState::default();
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

    #[must_use]
    pub fn runtime_bytes(&self) -> usize {
        self.history.bytes()
    }

    #[must_use]
    pub fn last_work_rows(&self) -> usize {
        self.last_work_rows
    }
}

/// Sparse incremental MACD state for host-owned indexed numeric sources that may contain hard gaps.
#[derive(Clone, Debug)]
pub struct IncrementalMacdState {
    fast_period: NonZeroUsize,
    slow_period: NonZeroUsize,
    signal_period: NonZeroUsize,
    history: RecursiveHistory<MacdState>,
    last_work_rows: usize,
}

/// One indexed HLC sample consumed by [`IncrementalStochasticState`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StochasticSample {
    pub high: f64,
    pub low: f64,
    pub close: f64,
}

#[derive(Clone, Copy, Debug, Default)]
struct IndexedStochasticState {
    previous_k: f64,
    has_k: bool,
    contiguous_samples: usize,
}

/// Sparse incremental Stochastic state with bounded `%D` tail retention.
#[derive(Clone, Debug)]
pub struct IncrementalStochasticState {
    k_period: NonZeroUsize,
    d_period: NonZeroUsize,
    history: RecursiveHistory<IndexedStochasticState>,
    tail_k: Vec<f64>,
    before_tail_k: Vec<f64>,
    source_len: usize,
    last_work_rows: usize,
}

impl IncrementalStochasticState {
    #[must_use]
    pub fn new(k_period: NonZeroUsize, d_period: NonZeroUsize) -> Self {
        Self {
            k_period,
            d_period,
            history: RecursiveHistory::new(),
            tail_k: Vec::new(),
            before_tail_k: Vec::new(),
            source_len: 0,
            last_work_rows: 0,
        }
    }

    pub fn rebuild_from_indexed<S, W>(
        &mut self,
        len: usize,
        from: usize,
        mut sample_at: S,
        mut write: W,
    ) where
        S: FnMut(usize) -> Option<StochasticSample>,
        W: FnMut(usize, StochasticPoint),
    {
        let requested = from.min(len);
        let k_period = self.k_period.get();
        let d_period = self.d_period.get();
        let realtime = requested >= self.source_len.saturating_sub(1) && len >= self.source_len;
        let state_from = if realtime {
            requested
        } else {
            requested.saturating_sub(d_period.saturating_sub(1))
        };
        let (start, mut state) = self.history.begin(len, state_from);
        self.last_work_rows = len.saturating_sub(start);
        let mut recent = std::collections::VecDeque::with_capacity(d_period.min(len));
        if realtime {
            if len == self.source_len && requested + 1 == len {
                recent.extend(self.before_tail_k.iter().copied());
            } else {
                recent.extend(self.tail_k.iter().copied());
            }
        }
        let mut before_tail_recent = Vec::new();
        let mut tail = None;
        let mut before_tail = None;
        for row in start..len {
            if row + 1 == len {
                before_tail_recent.clear();
                before_tail_recent.extend(recent.iter().copied());
            }
            let previous = state;
            let Some(current) = sample_at(row) else {
                state = IndexedStochasticState::default();
                recent.clear();
                self.history.checkpoint(row, state);
                if row >= requested {
                    write(row, StochasticPoint { k: None, d: None });
                }
                if row + 1 == len {
                    tail = Some(state);
                    before_tail = (row > 0).then_some(previous);
                }
                continue;
            };
            state.contiguous_samples = state.contiguous_samples.saturating_add(1);
            let k = if state.contiguous_samples < k_period {
                None
            } else {
                let window_start = row + 1 - k_period;
                let mut high = f64::NEG_INFINITY;
                let mut low = f64::INFINITY;
                let mut valid = true;
                for index in window_start..=row {
                    let sample = if index == row {
                        Some(current)
                    } else {
                        sample_at(index)
                    };
                    let Some(sample) = sample else {
                        valid = false;
                        break;
                    };
                    high = high.max(sample.high);
                    low = low.min(sample.low);
                }
                if valid {
                    let next = if high > low {
                        100.0 * (current.close - low) / (high - low)
                    } else if state.has_k {
                        state.previous_k
                    } else {
                        50.0
                    };
                    state.previous_k = next;
                    state.has_k = true;
                    Some(next)
                } else {
                    None
                }
            };
            let d = if let Some(k) = k {
                recent.push_back(k);
                if recent.len() > d_period {
                    recent.pop_front();
                }
                (recent.len() == d_period).then(|| recent.iter().sum::<f64>() / d_period as f64)
            } else {
                None
            };
            self.history.checkpoint(row, state);
            if row >= requested {
                write(row, StochasticPoint { k, d });
            }
            if row + 1 == len {
                tail = Some(state);
                before_tail = (row > 0).then_some(previous);
            }
        }
        self.history.finish(len, tail, before_tail);
        self.tail_k.clear();
        self.tail_k.extend(recent);
        self.before_tail_k.clear();
        self.before_tail_k.extend(before_tail_recent);
        self.source_len = len;
    }

    #[must_use]
    pub fn runtime_bytes(&self) -> usize {
        self.history
            .bytes()
            .saturating_add(self.tail_k.capacity() * std::mem::size_of::<f64>())
            .saturating_add(self.before_tail_k.capacity() * std::mem::size_of::<f64>())
    }

    #[must_use]
    pub fn last_work_rows(&self) -> usize {
        self.last_work_rows
    }
}

impl IncrementalMacdState {
    #[must_use]
    pub fn new(
        fast_period: NonZeroUsize,
        slow_period: NonZeroUsize,
        signal_period: NonZeroUsize,
    ) -> Self {
        Self {
            fast_period,
            slow_period,
            signal_period,
            history: RecursiveHistory::new(),
            last_work_rows: 0,
        }
    }

    pub fn rebuild_from_indexed<S, W>(
        &mut self,
        len: usize,
        from: usize,
        mut sample_at: S,
        mut write: W,
    ) where
        S: FnMut(usize) -> Option<f64>,
        W: FnMut(usize, MacdPoint),
    {
        let requested = from.min(len);
        let (start, mut accumulator) = self.history.begin(len, requested);
        self.last_work_rows = len.saturating_sub(start);
        let mut tail = None;
        let mut before_tail = None;
        for row in start..len {
            let previous = accumulator;
            let value = match sample_at(row) {
                Some(sample) => macd_step(
                    &mut accumulator,
                    sample,
                    self.fast_period.get(),
                    self.slow_period.get(),
                    self.signal_period.get(),
                ),
                None => {
                    accumulator = MacdState::default();
                    MacdPoint {
                        macd: None,
                        signal: None,
                        histogram: None,
                    }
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

    #[must_use]
    pub fn runtime_bytes(&self) -> usize {
        self.history.bytes()
    }

    #[must_use]
    pub fn last_work_rows(&self) -> usize {
        self.last_work_rows
    }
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

#[derive(Clone, Copy, Debug, Default)]
struct RsiState {
    gain: f64,
    loss: f64,
}

#[derive(Clone, Copy, Debug, Default)]
struct IndexedRsiState {
    previous_close: Option<f64>,
    seen_changes: usize,
    rsi: RsiState,
}

#[derive(Clone, Copy, Debug, Default)]
struct AtrState {
    previous_close: Option<f64>,
    seen: usize,
    seed_sum: f64,
    value: f64,
}

#[derive(Clone, Copy, Debug, Default)]
struct KeltnerState {
    middle: EmaState,
    atr: AtrState,
}

#[derive(Clone, Copy, Debug, Default)]
struct AdxDmiState {
    previous_high: Option<f64>,
    previous_low: Option<f64>,
    previous_close: Option<f64>,
    seen: usize,
    tr_sum: f64,
    plus_sum: f64,
    minus_sum: f64,
    tr_value: f64,
    plus_value: f64,
    minus_value: f64,
    dx_seen: usize,
    dx_sum: f64,
    adx: f64,
}

#[derive(Clone, Copy, Debug)]
struct ParabolicSarState {
    initialized: bool,
    rising: bool,
    sar: f64,
    extreme: f64,
    acceleration: f64,
    previous_high: f64,
    previous_low: f64,
    before_previous_high: Option<f64>,
    before_previous_low: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default)]
struct SuperTrendState {
    atr: AtrState,
    previous_close: Option<f64>,
    final_upper: f64,
    final_lower: f64,
    trend_up: bool,
    initialized: bool,
}

impl Default for ParabolicSarState {
    fn default() -> Self {
        Self {
            initialized: false,
            rising: true,
            sar: 0.0,
            extreme: 0.0,
            acceleration: 0.02,
            previous_high: 0.0,
            previous_low: 0.0,
            before_previous_high: None,
            before_previous_low: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct MacdState {
    fast: EmaState,
    slow: EmaState,
    signal: EmaState,
}

#[derive(Clone, Copy)]
struct DirectionalSample {
    high: f64,
    low: f64,
    close: f64,
}

fn indexed_rsi_step(state: &mut IndexedRsiState, sample: f64, period: usize) -> Option<f64> {
    if !sample.is_finite() {
        return None;
    }
    let previous_close = state.previous_close.replace(sample)?;
    let change = sample - previous_close;
    state.seen_changes = state.seen_changes.saturating_add(1);
    rsi_change_step(&mut state.rsi, change, period, state.seen_changes)
}

fn rsi_change_step(
    state: &mut RsiState,
    change: f64,
    period: usize,
    seen_changes: usize,
) -> Option<f64> {
    if seen_changes <= period {
        state.gain += change.max(0.0);
        state.loss += (-change).max(0.0);
        if seen_changes == period {
            state.gain /= period as f64;
            state.loss /= period as f64;
            Some(rsi_value(state.gain, state.loss))
        } else {
            None
        }
    } else {
        state.gain = (state.gain * (period as f64 - 1.0) + change.max(0.0)) / period as f64;
        state.loss = (state.loss * (period as f64 - 1.0) + (-change).max(0.0)) / period as f64;
        Some(rsi_value(state.gain, state.loss))
    }
}

fn macd_step(
    state: &mut MacdState,
    sample: f64,
    fast_period: usize,
    slow_period: usize,
    signal_period: usize,
) -> MacdPoint {
    let fast = ema_step(&mut state.fast, sample, fast_period);
    let slow = ema_step(&mut state.slow, sample, slow_period);
    let line = fast.zip(slow).map(|(fast, slow)| fast - slow);
    let signal = line.and_then(|line| ema_step(&mut state.signal, line, signal_period));
    MacdPoint {
        macd: line,
        signal,
        histogram: line.zip(signal).map(|(line, signal)| line - signal),
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct VwapState {
    day: i64,
    cumulative_pv: f64,
    cumulative_volume: f64,
    initialized: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct CumulativeCloseVolumeState {
    cumulative: f64,
    previous_close: f64,
    initialized: bool,
}

// A missing source price is not an observation. Volume whitespace has a separate policy.
fn valid_range(high: f64, low: f64) -> bool {
    high.is_finite() && low.is_finite()
}

fn valid_bar(high: f64, low: f64, close: f64) -> bool {
    valid_range(high, low) && close.is_finite()
}

#[derive(Clone, Copy, Debug, Default)]
struct VwapBandsState {
    period: i64,
    cumulative_pv: f64,
    cumulative_pv2: f64,
    cumulative_volume: f64,
    initialized: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct TwapState {
    period: i64,
    sum_tp: f64,
    count: u64,
    initialized: bool,
}

fn twap_step(
    state: &mut TwapState,
    time_unix_seconds: i64,
    high: f64,
    low: f64,
    close: f64,
    reset: VwapReset,
) -> Option<f64> {
    if !valid_bar(high, low, close) {
        return None;
    }
    let period = vwap_period_key(time_unix_seconds, reset);
    if !state.initialized || state.period != period {
        *state = TwapState {
            period,
            sum_tp: 0.0,
            count: 0,
            initialized: true,
        };
    }
    let typical = (high + low + close) / 3.0;
    state.sum_tp += typical;
    state.count += 1;
    Some(state.sum_tp / state.count as f64)
}

#[derive(Clone, Copy)]
struct VwapBandsSample {
    time_unix_seconds: i64,
    high: f64,
    low: f64,
    close: f64,
    volume: Option<f64>,
}

fn atr_step(state: &mut AtrState, sample: AtrSample, period: usize) -> Option<f64> {
    if !valid_bar(sample.high, sample.low, sample.close) {
        return None;
    }
    let previous_close = state.previous_close.replace(sample.close)?;
    let tr = (sample.high - sample.low)
        .max((sample.high - previous_close).abs())
        .max((sample.low - previous_close).abs());
    state.seen += 1;
    if state.seen <= period {
        state.seed_sum += tr;
        if state.seen == period {
            state.value = state.seed_sum / period as f64;
            Some(state.value)
        } else {
            None
        }
    } else {
        state.value = (state.value * (period as f64 - 1.0) + tr) / period as f64;
        Some(state.value)
    }
}

fn keltner_step(
    state: &mut KeltnerState,
    sample: AtrSample,
    period: usize,
    multiplier: f64,
) -> KeltnerPoint {
    if !valid_bar(sample.high, sample.low, sample.close) {
        return KeltnerPoint {
            upper: None,
            middle: None,
            lower: None,
        };
    }
    let middle = ema_step(&mut state.middle, sample.close, period);
    let range = atr_step(&mut state.atr, sample, period);
    match (middle, range) {
        (Some(middle), Some(range)) => {
            let spread = range * multiplier.max(0.0);
            KeltnerPoint {
                upper: Some(middle + spread),
                middle: Some(middle),
                lower: Some(middle - spread),
            }
        }
        _ => KeltnerPoint {
            upper: None,
            middle: None,
            lower: None,
        },
    }
}

fn adx_dmi_step(state: &mut AdxDmiState, sample: DirectionalSample, period: usize) -> AdxDmiPoint {
    if !valid_bar(sample.high, sample.low, sample.close) {
        return AdxDmiPoint {
            plus_di: None,
            minus_di: None,
            adx: None,
        };
    }
    let Some(previous_high) = state.previous_high.replace(sample.high) else {
        state.previous_low = Some(sample.low);
        state.previous_close = Some(sample.close);
        return AdxDmiPoint {
            plus_di: None,
            minus_di: None,
            adx: None,
        };
    };
    let previous_low = state.previous_low.replace(sample.low).unwrap_or(sample.low);
    let previous_close = state
        .previous_close
        .replace(sample.close)
        .unwrap_or(sample.close);
    let up_move = sample.high - previous_high;
    let down_move = previous_low - sample.low;
    let plus = if up_move > down_move && up_move > 0.0 {
        up_move
    } else {
        0.0
    };
    let minus = if down_move > up_move && down_move > 0.0 {
        down_move
    } else {
        0.0
    };
    let true_range = (sample.high - sample.low)
        .max((sample.high - previous_close).abs())
        .max((sample.low - previous_close).abs());
    state.seen += 1;
    if state.seen <= period {
        state.tr_sum += true_range;
        state.plus_sum += plus;
        state.minus_sum += minus;
        if state.seen < period {
            return AdxDmiPoint {
                plus_di: None,
                minus_di: None,
                adx: None,
            };
        }
        state.tr_value = state.tr_sum / period as f64;
        state.plus_value = state.plus_sum / period as f64;
        state.minus_value = state.minus_sum / period as f64;
    } else {
        state.tr_value = (state.tr_value * (period as f64 - 1.0) + true_range) / period as f64;
        state.plus_value = (state.plus_value * (period as f64 - 1.0) + plus) / period as f64;
        state.minus_value = (state.minus_value * (period as f64 - 1.0) + minus) / period as f64;
    }
    let (plus_di, minus_di, dx) = if state.tr_value > 0.0 {
        let plus_di = 100.0 * state.plus_value / state.tr_value;
        let minus_di = 100.0 * state.minus_value / state.tr_value;
        let denominator = plus_di + minus_di;
        let dx = if denominator > 0.0 {
            100.0 * (plus_di - minus_di).abs() / denominator
        } else {
            0.0
        };
        (plus_di, minus_di, dx)
    } else {
        (0.0, 0.0, 0.0)
    };
    state.dx_seen += 1;
    let adx = if state.dx_seen <= period {
        state.dx_sum += dx;
        (state.dx_seen == period).then(|| {
            state.adx = state.dx_sum / period as f64;
            state.adx
        })
    } else {
        state.adx = (state.adx * (period as f64 - 1.0) + dx) / period as f64;
        Some(state.adx)
    };
    AdxDmiPoint {
        plus_di: Some(plus_di),
        minus_di: Some(minus_di),
        adx,
    }
}

fn parabolic_sar_step(
    state: &mut ParabolicSarState,
    high: f64,
    low: f64,
    start: f64,
    increment: f64,
    max_step: f64,
) -> f64 {
    if !state.initialized {
        state.initialized = true;
        state.previous_high = high;
        state.previous_low = low;
        state.sar = low;
        state.extreme = high;
        state.acceleration = start;
        return state.sar;
    }
    let mut candidate = state.sar + state.acceleration * (state.extreme - state.sar);
    if state.rising {
        candidate = candidate.min(state.previous_low);
        if let Some(before) = state.before_previous_low {
            candidate = candidate.min(before);
        }
        if low < candidate {
            state.rising = false;
            candidate = state.extreme;
            state.extreme = low;
            state.acceleration = start;
        } else if high > state.extreme {
            state.extreme = high;
            state.acceleration = (state.acceleration + increment).min(max_step);
        }
    } else {
        candidate = candidate.max(state.previous_high);
        if let Some(before) = state.before_previous_high {
            candidate = candidate.max(before);
        }
        if high > candidate {
            state.rising = true;
            candidate = state.extreme;
            state.extreme = high;
            state.acceleration = start;
        } else if low < state.extreme {
            state.extreme = low;
            state.acceleration = (state.acceleration + increment).min(max_step);
        }
    }
    state.before_previous_high = Some(state.previous_high);
    state.before_previous_low = Some(state.previous_low);
    state.previous_high = high;
    state.previous_low = low;
    state.sar = candidate;
    candidate
}

fn supertrend_step(
    state: &mut SuperTrendState,
    sample: DirectionalSample,
    period: usize,
    multiplier: f64,
) -> Option<f64> {
    if !valid_bar(sample.high, sample.low, sample.close) {
        return None;
    }
    let atr = atr_step(
        &mut state.atr,
        AtrSample {
            high: sample.high,
            low: sample.low,
            close: sample.close,
        },
        period,
    );
    let previous_close = state.previous_close.replace(sample.close);
    let atr = atr?;
    let midpoint = (sample.high + sample.low) * 0.5;
    let spread = atr * multiplier.max(0.0);
    let basic_upper = midpoint + spread;
    let basic_lower = midpoint - spread;
    if !state.initialized {
        state.initialized = true;
        state.trend_up = true;
        state.final_upper = basic_upper;
        state.final_lower = basic_lower;
        return Some(basic_lower);
    }
    let previous_close = previous_close.unwrap_or(sample.close);
    if basic_upper < state.final_upper || previous_close > state.final_upper {
        state.final_upper = basic_upper;
    }
    if basic_lower > state.final_lower || previous_close < state.final_lower {
        state.final_lower = basic_lower;
    }
    if state.trend_up {
        if sample.close < state.final_lower {
            state.trend_up = false;
            Some(state.final_upper)
        } else {
            Some(state.final_lower)
        }
    } else if sample.close > state.final_upper {
        state.trend_up = true;
        Some(state.final_lower)
    } else {
        Some(state.final_upper)
    }
}

fn rolling_midpoint(highs: &[f64], lows: &[f64], row: usize, period: usize) -> Option<f64> {
    if row + 1 < period {
        return None;
    }
    let start = row + 1 - period;
    if !(start..=row).all(|index| valid_range(highs[index], lows[index])) {
        return Some(f64::NAN);
    }
    let high = highs[start..=row]
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    let low = lows[start..=row]
        .iter()
        .copied()
        .fold(f64::INFINITY, f64::min);
    Some((high + low) * 0.5)
}

fn vwap_step(state: &mut VwapState, sample: VwapSample) -> f64 {
    if !valid_bar(sample.high, sample.low, sample.close) {
        return f64::NAN;
    }
    let day = sample.time_unix_seconds.div_euclid(86_400);
    if !state.initialized || state.day != day {
        *state = VwapState {
            day,
            initialized: true,
            ..VwapState::default()
        };
    }
    let typical = (sample.high + sample.low + sample.close) / 3.0;
    let volume = sample.volume.unwrap_or(1.0).max(0.0);
    state.cumulative_pv += typical * volume;
    state.cumulative_volume += volume;
    if state.cumulative_volume > 0.0 {
        state.cumulative_pv / state.cumulative_volume
    } else {
        typical
    }
}

fn obv_step(state: &mut CumulativeCloseVolumeState, close: f64, volume: f64) -> f64 {
    if !close.is_finite() {
        return f64::NAN;
    }
    if !state.initialized {
        state.previous_close = close;
        state.initialized = true;
        return state.cumulative;
    }
    let volume = volume.max(0.0);
    if close > state.previous_close {
        state.cumulative += volume;
    } else if close < state.previous_close {
        state.cumulative -= volume;
    }
    state.previous_close = close;
    state.cumulative
}

fn vwap_bands_step(
    state: &mut VwapBandsState,
    sample: VwapBandsSample,
    reset: VwapReset,
    standard_deviation: f64,
    percent: f64,
) -> VwapBandsPoint {
    if !valid_bar(sample.high, sample.low, sample.close) {
        return VwapBandsPoint {
            basis: None,
            standard_upper: None,
            standard_lower: None,
            percent_upper: None,
            percent_lower: None,
        };
    }
    let period = vwap_period_key(sample.time_unix_seconds, reset);
    if !state.initialized || state.period != period {
        *state = VwapBandsState {
            period,
            initialized: true,
            ..VwapBandsState::default()
        };
    }
    let typical = (sample.high + sample.low + sample.close) / 3.0;
    let volume = sample.volume.unwrap_or(1.0).max(0.0);
    state.cumulative_pv += typical * volume;
    state.cumulative_pv2 += typical * typical * volume;
    state.cumulative_volume += volume;
    let basis = if state.cumulative_volume > 0.0 {
        state.cumulative_pv / state.cumulative_volume
    } else {
        typical
    };
    let variance = if state.cumulative_volume > 0.0 {
        (state.cumulative_pv2 / state.cumulative_volume - basis * basis).max(0.0)
    } else {
        0.0
    };
    let spread = variance.sqrt() * standard_deviation.max(0.0);
    let percent = percent.max(0.0) / 100.0;
    VwapBandsPoint {
        basis: Some(basis),
        standard_upper: Some(basis + spread),
        standard_lower: Some(basis - spread),
        percent_upper: Some(basis * (1.0 + percent)),
        percent_lower: Some(basis * (1.0 - percent)),
    }
}

fn vwap_period_key(seconds: i64, reset: VwapReset) -> i64 {
    let days = seconds.div_euclid(86_400);
    match reset {
        VwapReset::Session => days,
        VwapReset::Weekly => days.div_euclid(7),
        VwapReset::Monthly => month_key(days),
    }
}

// Proleptic Gregorian month key from Unix days (Howard Hinnant's civil-from-days reduction).
fn month_key(days: i64) -> i64 {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 }.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096).div_euclid(365);
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2).div_euclid(153);
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    year * 12 + month
}

#[derive(Clone, Debug)]
enum IncrementalKind {
    Sma {
        period: usize,
    },
    Ema {
        period: usize,
        state: RecursiveHistory<EmaState>,
    },
    Vwma {
        period: usize,
    },
    Cci {
        period: usize,
    },
    StochasticRsi {
        rsi_period: usize,
        stochastic_period: usize,
        state: RecursiveHistory<StochasticRsiState>,
    },
    Donchian {
        period: usize,
    },
    PivotPoints {
        kind: PivotKind,
        state: RecursiveHistory<PivotState>,
    },
    Keltner {
        period: usize,
        multiplier: f64,
        state: RecursiveHistory<KeltnerState>,
    },
    AdxDmi {
        period: usize,
        state: RecursiveHistory<AdxDmiState>,
    },
    ParabolicSar {
        start: f64,
        increment: f64,
        max: f64,
        state: RecursiveHistory<ParabolicSarState>,
    },
    SuperTrend {
        period: usize,
        multiplier: f64,
        state: RecursiveHistory<SuperTrendState>,
    },
    Ichimoku {
        conversion_period: usize,
        base_period: usize,
        span_b_period: usize,
    },
    Bollinger {
        period: usize,
        deviation: f64,
    },
    Rsi {
        period: usize,
        state: RecursiveHistory<IndexedRsiState>,
    },
    Macd {
        fast_period: usize,
        slow_period: usize,
        signal_period: usize,
        state: RecursiveHistory<MacdState>,
    },
    Stochastic {
        k_period: usize,
        d_period: usize,
        state: RecursiveHistory<StochasticCarry>,
        tail_k: Vec<f64>,
        source_len: usize,
    },
    Atr {
        period: usize,
        state: RecursiveHistory<AtrState>,
    },
    Vwap {
        state: RecursiveHistory<VwapState>,
    },
    Obv {
        state: RecursiveHistory<CumulativeCloseVolumeState>,
    },
    RelativeVolume {
        period: usize,
    },
    Cmf {
        period: usize,
    },
    Mfi {
        period: usize,
        state: RecursiveHistory<MfiState>,
    },
    Volume {
        period: usize,
        /// Present when the volume average is exponential; `None` keeps the simple window.
        ema_state: Option<RecursiveHistory<EmaState>>,
    },
    VwapBands {
        reset: VwapReset,
        standard_deviation: f64,
        percent: f64,
        state: RecursiveHistory<VwapBandsState>,
    },
    SqueezeMomentum {
        bb_period: usize,
        bb_mult: f64,
        kc_period: usize,
        kc_mult: f64,
        /// Per-row squeeze flag aligned with `outputs[1]`: `1` = squeeze ON (red), `2` = OFF
        /// (green), `0` = blank/gap.
        squeeze_flags: Vec<u8>,
    },
    Twap {
        reset: VwapReset,
        state: RecursiveHistory<TwapState>,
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

    pub fn vwma(period: usize) -> Self {
        Self::new(IncrementalKind::Vwma { period }, 1)
    }

    pub fn cci(period: usize) -> Self {
        Self::new(IncrementalKind::Cci { period }, 1)
    }

    pub fn stochastic_rsi(rsi_period: usize, stochastic_period: usize) -> Self {
        Self::new(
            IncrementalKind::StochasticRsi {
                rsi_period,
                stochastic_period,
                state: RecursiveHistory::new(),
            },
            1,
        )
    }

    pub fn donchian(period: usize) -> Self {
        Self::new(IncrementalKind::Donchian { period }, 3)
    }

    pub fn pivot_points(kind: PivotKind) -> Self {
        Self::new(
            IncrementalKind::PivotPoints {
                kind,
                state: RecursiveHistory::new(),
            },
            5,
        )
    }

    pub fn keltner(period: usize, multiplier: f64) -> Self {
        Self::new(
            IncrementalKind::Keltner {
                period,
                multiplier,
                state: RecursiveHistory::new(),
            },
            3,
        )
    }

    pub fn adx_dmi(period: usize) -> Self {
        Self::new(
            IncrementalKind::AdxDmi {
                period,
                state: RecursiveHistory::new(),
            },
            3,
        )
    }

    pub fn parabolic_sar() -> Self {
        Self::parabolic_sar_with_params(0.02, 0.02, 0.20)
    }

    pub fn parabolic_sar_with_params(start: f64, increment: f64, max: f64) -> Self {
        Self::new(
            IncrementalKind::ParabolicSar {
                start,
                increment,
                max,
                state: RecursiveHistory::new(),
            },
            1,
        )
    }

    pub fn supertrend(period: usize, multiplier: f64) -> Self {
        Self::new(
            IncrementalKind::SuperTrend {
                period,
                multiplier,
                state: RecursiveHistory::new(),
            },
            1,
        )
    }

    pub fn ichimoku() -> Self {
        Self::ichimoku_with_periods(9, 26, 52)
    }

    pub fn ichimoku_with_periods(
        conversion_period: usize,
        base_period: usize,
        span_b_period: usize,
    ) -> Self {
        Self::new(
            IncrementalKind::Ichimoku {
                conversion_period,
                base_period,
                span_b_period,
            },
            5,
        )
    }

    pub fn bollinger(period: usize, deviation: f64) -> Self {
        Self::new(IncrementalKind::Bollinger { period, deviation }, 3)
    }

    pub fn rsi(period: usize) -> Self {
        Self::new(
            IncrementalKind::Rsi {
                period,
                state: RecursiveHistory::new(),
            },
            1,
        )
    }

    pub fn macd(fast_period: usize, slow_period: usize, signal_period: usize) -> Self {
        Self::new(
            IncrementalKind::Macd {
                fast_period,
                slow_period,
                signal_period,
                state: RecursiveHistory::new(),
            },
            3,
        )
    }

    pub fn stochastic(k_period: usize, d_period: usize) -> Self {
        Self::new(
            IncrementalKind::Stochastic {
                k_period,
                d_period,
                state: RecursiveHistory::new(),
                tail_k: Vec::new(),
                source_len: 0,
            },
            2,
        )
    }

    pub fn atr(period: usize) -> Self {
        Self::new(
            IncrementalKind::Atr {
                period,
                state: RecursiveHistory::new(),
            },
            1,
        )
    }

    pub fn vwap() -> Self {
        Self::new(
            IncrementalKind::Vwap {
                state: RecursiveHistory::new(),
            },
            1,
        )
    }

    pub fn obv() -> Self {
        Self::new(
            IncrementalKind::Obv {
                state: RecursiveHistory::new(),
            },
            1,
        )
    }

    pub fn relative_volume(period: usize) -> Self {
        Self::new(IncrementalKind::RelativeVolume { period }, 1)
    }

    pub fn cmf(period: usize) -> Self {
        Self::new(IncrementalKind::Cmf { period }, 1)
    }

    pub fn mfi(period: usize) -> Self {
        Self::new(
            IncrementalKind::Mfi {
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

    pub fn vwap_bands(reset: VwapReset, standard_deviation: f64, percent: f64) -> Self {
        Self::new(
            IncrementalKind::VwapBands {
                reset,
                standard_deviation,
                percent,
                state: RecursiveHistory::new(),
            },
            5,
        )
    }

    pub fn squeeze_momentum(
        bb_period: usize,
        bb_mult: f64,
        kc_period: usize,
        kc_mult: f64,
    ) -> Self {
        Self::new(
            IncrementalKind::SqueezeMomentum {
                bb_period,
                bb_mult,
                kc_period,
                kc_mult,
                squeeze_flags: Vec::new(),
            },
            2,
        )
    }

    pub fn twap(reset: VwapReset) -> Self {
        Self::new(
            IncrementalKind::Twap {
                reset,
                state: RecursiveHistory::new(),
            },
            1,
        )
    }

    /// Squeeze-state flags (`1` = squeeze ON, `2` = squeeze OFF, `0` = blank) aligned to
    /// output 1 of [`IncrementalState::squeeze_momentum`].
    pub fn squeeze_flags(&self) -> Option<&[u8]> {
        match &self.kind {
            IncrementalKind::SqueezeMomentum { squeeze_flags, .. } => {
                Some(squeeze_flags.as_slice())
            }
            _ => None,
        }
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
        if let IncrementalKind::SqueezeMomentum { squeeze_flags, .. } = &mut self.kind {
            squeeze_flags.clear();
            if squeeze_flags.capacity() > MAX_RETAINED_ROWS {
                squeeze_flags.shrink_to(MAX_RETAINED_ROWS);
            }
        }
    }

    pub fn runtime_bytes(&self) -> usize {
        match &self.kind {
            IncrementalKind::Ema { state, .. } => state.bytes(),
            IncrementalKind::Rsi { state, .. } => state.bytes(),
            IncrementalKind::Macd { state, .. } => state.bytes(),
            IncrementalKind::Stochastic { state, tail_k, .. } => {
                state.bytes_with(StochasticCarry::bytes)
                    + tail_k.capacity() * std::mem::size_of::<f64>()
            }
            IncrementalKind::Atr { state, .. } => state.bytes(),
            IncrementalKind::Keltner { state, .. } => state.bytes(),
            IncrementalKind::AdxDmi { state, .. } => state.bytes(),
            IncrementalKind::ParabolicSar { state, .. } => state.bytes(),
            IncrementalKind::SuperTrend { state, .. } => state.bytes(),
            IncrementalKind::Ichimoku { .. } => 0,
            IncrementalKind::Vwap { state } => state.bytes(),
            IncrementalKind::Twap { state, .. } => state.bytes(),
            IncrementalKind::Obv { state } => state.bytes(),
            IncrementalKind::RelativeVolume { .. } => 0,
            IncrementalKind::Cmf { .. } => 0,
            IncrementalKind::Mfi { state, .. } => state.bytes_with(|saved| {
                saved.references.capacity() * std::mem::size_of::<Option<f64>>()
            }),
            IncrementalKind::Volume { ema_state, .. } => {
                ema_state.as_ref().map_or(0, RecursiveHistory::bytes)
            }
            IncrementalKind::VwapBands { state, .. } => state.bytes(),
            IncrementalKind::Sma { .. }
            | IncrementalKind::Bollinger { .. }
            | IncrementalKind::Vwma { .. }
            | IncrementalKind::Cci { .. }
            | IncrementalKind::Donchian { .. }
            | IncrementalKind::SqueezeMomentum { .. } => 0,
            IncrementalKind::StochasticRsi { state, .. } => {
                state.bytes_with(|saved| saved.window.capacity() * std::mem::size_of::<f64>())
            }
            IncrementalKind::PivotPoints { state, .. } => state.bytes(),
        }
    }

    pub fn transfer_capacity_bytes(&self) -> usize {
        let output_bytes: usize = self.outputs[..self.output_count]
            .iter()
            .map(|output| output.capacity() * std::mem::size_of::<f64>())
            .sum();
        let extra = match &self.kind {
            IncrementalKind::SqueezeMomentum { squeeze_flags, .. } => squeeze_flags.capacity(),
            _ => 0,
        };
        output_bytes + extra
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
            IncrementalKind::Vwma { period } => {
                let start = self.output_from[0];
                self.last_work_rows = n - start;
                for row in start..n {
                    self.outputs[0].push(
                        vwma_at(input.close, input.volume, row, *period)
                            .expect("VWMA after warmup"),
                    );
                }
            }
            IncrementalKind::Cci { period } => {
                let start = self.output_from[0];
                self.last_work_rows = window_work_rows(n, start, *period);
                for row in start..n {
                    self.outputs[0].push(cci_at(input.high, input.low, input.close, row, *period));
                }
            }
            IncrementalKind::StochasticRsi {
                rsi_period,
                stochastic_period,
                state,
            } => {
                let (start, mut accumulator) = state.begin(n, requested);
                self.last_work_rows = n - start;
                let mut tail = None;
                let mut before_tail = None;
                for (row, &close) in input.close.iter().enumerate().take(n).skip(start) {
                    let previous = (row + 1 == n && row > 0).then(|| accumulator.clone());
                    let value = stochastic_rsi_step(
                        &mut accumulator,
                        close,
                        *rsi_period,
                        *stochastic_period,
                    );
                    if (row + 1).is_multiple_of(CHECKPOINT_INTERVAL) {
                        state.checkpoint(row, accumulator.clone());
                    }
                    if row >= self.output_from[0] {
                        self.outputs[0].push(value.unwrap_or(f64::NAN));
                    }
                    if row + 1 == n {
                        tail = Some(accumulator.clone());
                        before_tail = previous;
                    }
                }
                state.finish(n, tail, before_tail);
            }
            IncrementalKind::Donchian { period } => {
                let start = self.output_from[0];
                self.last_work_rows = window_work_rows(n, start, *period);
                for row in start..n {
                    let (upper, middle, lower) = donchian_at(input.high, input.low, row, *period);
                    self.outputs[0].push(upper);
                    self.outputs[1].push(middle);
                    self.outputs[2].push(lower);
                }
            }
            IncrementalKind::PivotPoints { kind, state } => {
                let (start, mut accumulator) = state.begin(n, requested);
                self.last_work_rows = n - start;
                let mut tail = None;
                let mut before_tail = None;
                for row in start..n {
                    let previous = accumulator;
                    let point = pivot_step(
                        &mut accumulator,
                        input.times[row],
                        [
                            input.open.get(row).copied().unwrap_or(f64::NAN),
                            input.high[row],
                            input.low[row],
                            input.close[row],
                        ],
                        *kind,
                    );
                    state.checkpoint(row, accumulator);
                    if row >= self.output_from[0] {
                        self.outputs[0].push(point.pivot.unwrap_or(f64::NAN));
                        self.outputs[1].push(point.resistance_1.unwrap_or(f64::NAN));
                        self.outputs[2].push(point.support_1.unwrap_or(f64::NAN));
                        self.outputs[3].push(point.resistance_2.unwrap_or(f64::NAN));
                        self.outputs[4].push(point.support_2.unwrap_or(f64::NAN));
                    }
                    if row + 1 == n {
                        tail = Some(accumulator);
                        before_tail = (row > 0).then_some(previous);
                    }
                }
                state.finish(n, tail, before_tail);
            }
            IncrementalKind::Ichimoku {
                conversion_period,
                base_period,
                span_b_period,
            } => {
                let start = self.output_from[..self.output_count]
                    .iter()
                    .copied()
                    .min()
                    .unwrap_or(n);
                let lookback = (*conversion_period).max(*base_period).max(*span_b_period);
                self.last_work_rows = window_work_rows(n, start, lookback);
                for row in start..n {
                    let point = ichimoku_at(
                        input.high,
                        input.low,
                        input.close,
                        row,
                        *conversion_period,
                        *base_period,
                        *span_b_period,
                    );
                    let values = [
                        point.conversion,
                        point.base,
                        point.leading_a,
                        point.leading_b,
                        point.lagging,
                    ];
                    for (output_index, value) in values.into_iter().enumerate() {
                        if row >= self.output_from[output_index] {
                            self.outputs[output_index].push(value.unwrap_or(f64::NAN));
                        }
                    }
                }
            }
            IncrementalKind::Keltner {
                period,
                multiplier,
                state,
            } => {
                let (start, mut accumulator) = state.begin(n, requested);
                self.last_work_rows = n - start;
                let mut tail = None;
                let mut before_tail = None;
                for row in start..n {
                    let previous = accumulator;
                    let point = keltner_step(
                        &mut accumulator,
                        AtrSample {
                            high: input.high[row],
                            low: input.low[row],
                            close: input.close[row],
                        },
                        *period,
                        *multiplier,
                    );
                    state.checkpoint(row, accumulator);
                    if row >= self.output_from[0] {
                        self.outputs[0].push(point.upper.unwrap_or(f64::NAN));
                        self.outputs[1].push(point.middle.unwrap_or(f64::NAN));
                        self.outputs[2].push(point.lower.unwrap_or(f64::NAN));
                    }
                    if row + 1 == n {
                        tail = Some(accumulator);
                        before_tail = (row > 0).then_some(previous);
                    }
                }
                state.finish(n, tail, before_tail);
            }
            IncrementalKind::AdxDmi { period, state } => {
                let (start, mut accumulator) = state.begin(n, requested);
                self.last_work_rows = n - start;
                let mut tail = None;
                let mut before_tail = None;
                for row in start..n {
                    let previous = accumulator;
                    let point = adx_dmi_step(
                        &mut accumulator,
                        DirectionalSample {
                            high: input.high[row],
                            low: input.low[row],
                            close: input.close[row],
                        },
                        *period,
                    );
                    state.checkpoint(row, accumulator);
                    if row >= self.output_from[0] {
                        self.outputs[0].push(point.plus_di.unwrap_or(f64::NAN));
                        self.outputs[1].push(point.minus_di.unwrap_or(f64::NAN));
                    }
                    if row >= self.output_from[2] {
                        self.outputs[2].push(point.adx.unwrap_or(f64::NAN));
                    }
                    if row + 1 == n {
                        tail = Some(accumulator);
                        before_tail = (row > 0).then_some(previous);
                    }
                }
                state.finish(n, tail, before_tail);
            }
            IncrementalKind::ParabolicSar {
                start: af_start,
                increment,
                max,
                state,
            } => {
                let (start, mut accumulator) = state.begin(n, requested);
                self.last_work_rows = n - start;
                let mut tail = None;
                let mut before_tail = None;
                for row in start..n {
                    let previous = accumulator;
                    let value = valid_range(input.high[row], input.low[row]).then(|| {
                        parabolic_sar_step(
                            &mut accumulator,
                            input.high[row],
                            input.low[row],
                            *af_start,
                            *increment,
                            *max,
                        )
                    });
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
            IncrementalKind::SuperTrend {
                period,
                multiplier,
                state,
            } => {
                let (start, mut accumulator) = state.begin(n, requested);
                self.last_work_rows = n - start;
                let mut tail = None;
                let mut before_tail = None;
                for row in start..n {
                    let previous = accumulator;
                    let value = supertrend_step(
                        &mut accumulator,
                        DirectionalSample {
                            high: input.high[row],
                            low: input.low[row],
                            close: input.close[row],
                        },
                        *period,
                        *multiplier,
                    );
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
            IncrementalKind::Bollinger { period, deviation } => {
                let start = self.output_from[0];
                self.last_work_rows = n - start;
                let factor = deviation.max(0.0);
                for row in start..n {
                    let window = &input.close[row + 1 - *period..=row];
                    let mean = window.iter().sum::<f64>() / *period as f64;
                    let variance = window
                        .iter()
                        .map(|value| (value - mean).powi(2))
                        .sum::<f64>()
                        / *period as f64;
                    let spread = variance.sqrt() * factor;
                    self.outputs[0].push(mean + spread);
                    self.outputs[1].push(mean);
                    self.outputs[2].push(mean - spread);
                }
            }
            IncrementalKind::Rsi { period, state } => {
                let (start, mut accumulator) = state.begin(n, requested);
                self.last_work_rows = n - start;
                let mut tail = None;
                let mut before_tail = None;
                for (row, &close) in input.close.iter().enumerate().take(n).skip(start) {
                    let previous = accumulator;
                    let value = indexed_rsi_step(&mut accumulator, close, *period);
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
            IncrementalKind::Macd {
                fast_period,
                slow_period,
                signal_period,
                state,
            } => {
                let (start, mut accumulator) = state.begin(n, requested);
                self.last_work_rows = n - start;
                let mut tail = None;
                let mut before_tail = None;
                for (row, &close) in input.close.iter().enumerate().take(n).skip(start) {
                    let previous = accumulator;
                    let point = macd_step(
                        &mut accumulator,
                        close,
                        *fast_period,
                        *slow_period,
                        *signal_period,
                    );
                    state.checkpoint(row, accumulator);
                    if row >= self.output_from[0] {
                        self.outputs[0].push(point.macd.unwrap_or(f64::NAN));
                    }
                    if row >= self.output_from[1] {
                        self.outputs[1].push(point.signal.unwrap_or(f64::NAN));
                        self.outputs[2].push(point.histogram.unwrap_or(f64::NAN));
                    }
                    if row + 1 == n {
                        tail = Some(accumulator);
                        before_tail = (row > 0).then_some(previous);
                    }
                }
                state.finish(n, tail, before_tail);
            }
            IncrementalKind::Stochastic {
                k_period,
                d_period,
                state,
                tail_k,
                source_len,
            } => {
                let realtime = requested >= source_len.saturating_sub(1) && n >= *source_len;
                let state_from = if realtime {
                    requested
                } else {
                    requested.saturating_sub(d_period.saturating_sub(1))
                };
                let (start, mut carry) = state.begin(n, state_from);
                self.last_work_rows = n - start;
                let mut recent = std::collections::VecDeque::with_capacity(*d_period);
                if realtime {
                    recent.extend(tail_k.iter().copied());
                    if n == *source_len && requested + 1 == n {
                        recent.pop_back();
                    }
                }
                let mut tail = None;
                let mut before_tail = None;
                for row in start..n {
                    let previous = if row + 1 == n {
                        Some(carry.clone())
                    } else {
                        None
                    };
                    let valid = valid_bar(input.high[row], input.low[row], input.close[row]);
                    if valid {
                        carry.advance(input.high[row], input.low[row], input.close[row], *k_period);
                    }
                    let k = if row + 1 < *k_period {
                        50.0
                    } else if !valid
                        || !(row + 1 - *k_period..=row).all(|index| {
                            valid_bar(input.high[index], input.low[index], input.close[index])
                        })
                    {
                        f64::NAN
                    } else {
                        carry.previous_k
                    };
                    if (row + 1).is_multiple_of(CHECKPOINT_INTERVAL) {
                        state.checkpoint(row, carry.clone());
                    }
                    if row + 1 >= *k_period {
                        recent.push_back(k);
                        if recent.len() > *d_period {
                            recent.pop_front();
                        }
                    }
                    if row >= self.output_from[0] {
                        self.outputs[0].push(k);
                    }
                    if row >= self.output_from[1] {
                        debug_assert_eq!(recent.len(), *d_period);
                        self.outputs[1].push(recent.iter().sum::<f64>() / *d_period as f64);
                    }
                    if row + 1 == n {
                        tail = Some(carry.clone());
                        before_tail = if row > 0 { previous } else { None };
                    }
                }
                state.finish(n, tail, before_tail);
                tail_k.clear();
                tail_k.extend(recent);
                *source_len = n;
            }
            IncrementalKind::Atr { period, state } => {
                let (start, mut accumulator) = state.begin(n, requested);
                self.last_work_rows = n - start;
                let mut tail = None;
                let mut before_tail = None;
                for row in start..n {
                    let previous = accumulator;
                    let value = atr_step(
                        &mut accumulator,
                        AtrSample {
                            high: input.high[row],
                            low: input.low[row],
                            close: input.close[row],
                        },
                        *period,
                    );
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
            IncrementalKind::Vwap { state } => {
                let (start, mut accumulator) = state.begin(n, requested);
                self.last_work_rows = n - start;
                let mut tail = None;
                let mut before_tail = None;
                for row in start..n {
                    let previous = accumulator;
                    let value = vwap_step(
                        &mut accumulator,
                        VwapSample {
                            time_unix_seconds: input.times[row],
                            high: input.high[row],
                            low: input.low[row],
                            close: input.close[row],
                            volume: input.volume.get(row).copied(),
                        },
                    );
                    state.checkpoint(row, accumulator);
                    if row >= self.output_from[0] {
                        self.outputs[0].push(value);
                    }
                    if row + 1 == n {
                        tail = Some(accumulator);
                        before_tail = (row > 0).then_some(previous);
                    }
                }
                state.finish(n, tail, before_tail);
            }
            IncrementalKind::Obv { state } => {
                let (start, mut accumulator) = state.begin(n, requested);
                self.last_work_rows = n - start;
                let mut tail = None;
                let mut before_tail = None;
                for row in start..n {
                    let previous = accumulator;
                    let value = obv_step(
                        &mut accumulator,
                        input.close[row],
                        input.volume.get(row).copied().unwrap_or(0.0),
                    );
                    state.checkpoint(row, accumulator);
                    if row >= self.output_from[0] {
                        self.outputs[0].push(value);
                    }
                    if row + 1 == n {
                        tail = Some(accumulator);
                        before_tail = (row > 0).then_some(previous);
                    }
                }
                state.finish(n, tail, before_tail);
            }
            IncrementalKind::RelativeVolume { period } => {
                let start = self.output_from[0];
                self.last_work_rows = n - start;
                let volume_at =
                    |index: usize| input.volume.get(index).copied().unwrap_or(0.0).max(0.0);
                for row in start..n {
                    let sum = (row - *period..row).map(volume_at).sum::<f64>();
                    self.outputs[0].push(
                        if !input.close[row - *period..=row]
                            .iter()
                            .all(|v| v.is_finite())
                        {
                            f64::NAN
                        } else if sum > 0.0 {
                            volume_at(row) * *period as f64 / sum
                        } else {
                            f64::NAN
                        },
                    );
                }
            }
            IncrementalKind::Cmf { period } => {
                // Like the dense formula, rows without a volume entry have no output.
                let n = n.min(input.volume.len());
                let start = self.output_from[0];
                self.last_work_rows = window_work_rows(n, start, *period);
                for row in start..n {
                    self.outputs[0].push(cmf_at(
                        input.high,
                        input.low,
                        input.close,
                        input.volume,
                        row,
                        *period,
                    ));
                }
            }
            IncrementalKind::Mfi { period, state } => {
                // Like the dense formula, rows without a volume entry have no output.
                let n = n.min(input.volume.len());
                let (start, mut accumulator) = state.begin(n, requested);
                self.last_work_rows = window_work_rows(n, start, *period);
                let mut tail = None;
                let mut before_tail = None;
                for row in start..n {
                    let previous = (row + 1 == n && row > 0).then(|| accumulator.clone());
                    let reference = mfi_advance(
                        &mut accumulator,
                        input.high,
                        input.low,
                        input.close,
                        row,
                        *period,
                    );
                    if (row + 1).is_multiple_of(CHECKPOINT_INTERVAL) {
                        state.checkpoint(row, accumulator.clone());
                    }
                    if row >= self.output_from[0] {
                        self.outputs[0].push(mfi_at(
                            input.high,
                            input.low,
                            input.close,
                            input.volume,
                            row,
                            *period,
                            reference,
                        ));
                    }
                    if row + 1 == n {
                        tail = Some(accumulator.clone());
                        before_tail = previous;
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
            IncrementalKind::VwapBands {
                reset,
                standard_deviation,
                percent,
                state,
            } => {
                let (start, mut accumulator) = state.begin(n, requested);
                self.last_work_rows = n - start;
                let mut tail = None;
                let mut before_tail = None;
                for row in start..n {
                    let previous = accumulator;
                    let point = vwap_bands_step(
                        &mut accumulator,
                        VwapBandsSample {
                            time_unix_seconds: input.times[row],
                            high: input.high[row],
                            low: input.low[row],
                            close: input.close[row],
                            volume: input.volume.get(row).copied(),
                        },
                        *reset,
                        *standard_deviation,
                        *percent,
                    );
                    state.checkpoint(row, accumulator);
                    if row >= self.output_from[0] {
                        self.outputs[0].push(point.basis.unwrap_or(f64::NAN));
                        self.outputs[1].push(point.standard_upper.unwrap_or(f64::NAN));
                        self.outputs[2].push(point.standard_lower.unwrap_or(f64::NAN));
                        self.outputs[3].push(point.percent_upper.unwrap_or(f64::NAN));
                        self.outputs[4].push(point.percent_lower.unwrap_or(f64::NAN));
                    }
                    if row + 1 == n {
                        tail = Some(accumulator);
                        before_tail = (row > 0).then_some(previous);
                    }
                }
                state.finish(n, tail, before_tail);
            }
            IncrementalKind::SqueezeMomentum {
                bb_period,
                bb_mult,
                kc_period,
                kc_mult,
                squeeze_flags,
            } => {
                let start = self.output_from[0];
                let width = squeeze_window_width(*bb_period, *kc_period);
                self.last_work_rows = window_work_rows(n, start, width);
                squeeze_flags.clear();
                let rows = n.saturating_sub(start);
                if squeeze_flags.capacity() < rows {
                    squeeze_flags.reserve(rows);
                }
                let params = SqueezeParams {
                    bb_period: *bb_period,
                    bb_mult: *bb_mult,
                    kc_period: *kc_period,
                    kc_mult: *kc_mult,
                };
                for row in start..n {
                    let (momentum, flag) =
                        squeeze_momentum_at(input.high, input.low, input.close, row, params);
                    self.outputs[0].push(momentum);
                    self.outputs[1].push(if flag != 0 { 0.0 } else { f64::NAN });
                    squeeze_flags.push(flag);
                }
            }
            IncrementalKind::Twap { reset, state } => {
                let (start, mut accumulator) = state.begin(n, requested);
                self.last_work_rows = n - start;
                let mut tail = None;
                let mut before_tail = None;
                for row in start..n {
                    let previous = accumulator;
                    let value = twap_step(
                        &mut accumulator,
                        input.times[row],
                        input.high[row],
                        input.low[row],
                        input.close[row],
                        *reset,
                    );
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
        }
    }
}

/// Source rows read when every output row from `start` reads the `span` rows ending at it.
fn window_work_rows(n: usize, start: usize, span: usize) -> usize {
    if start >= n {
        0
    } else {
        n - (start + 1).saturating_sub(span)
    }
}

fn output_starts(kind: &IncrementalKind) -> [usize; MAX_OUTPUTS] {
    match kind {
        IncrementalKind::Sma { period }
        | IncrementalKind::Ema { period, .. }
        | IncrementalKind::Vwma { period }
        | IncrementalKind::Cci { period }
        | IncrementalKind::Cmf { period } => [period.saturating_sub(1), 0, 0, 0, 0],
        IncrementalKind::StochasticRsi {
            rsi_period,
            stochastic_period,
            ..
        } => [
            rsi_period
                .saturating_add(*stochastic_period)
                .saturating_sub(1),
            0,
            0,
            0,
            0,
        ],
        IncrementalKind::Donchian { period } => [
            period.saturating_sub(1),
            period.saturating_sub(1),
            period.saturating_sub(1),
            0,
            0,
        ],
        IncrementalKind::PivotPoints { .. } => [0; MAX_OUTPUTS],
        IncrementalKind::Keltner { period, .. } => [*period, *period, *period, 0, 0],
        IncrementalKind::AdxDmi { period, .. } => {
            let start = period.saturating_add(period.saturating_sub(1));
            [*period, *period, start, 0, 0]
        }
        IncrementalKind::ParabolicSar { .. } => [0, 0, 0, 0, 0],
        IncrementalKind::SuperTrend { period, .. } => [*period, 0, 0, 0, 0],
        IncrementalKind::Ichimoku {
            conversion_period,
            base_period,
            span_b_period,
        } => [
            conversion_period.saturating_sub(1),
            base_period.saturating_sub(1),
            (*conversion_period).max(*base_period).saturating_sub(1),
            span_b_period.saturating_sub(1),
            0,
        ],
        IncrementalKind::Bollinger { period, .. } => {
            let mut starts = [0; MAX_OUTPUTS];
            starts[..3].fill(period.saturating_sub(1));
            starts
        }
        IncrementalKind::RelativeVolume { period }
        | IncrementalKind::Rsi { period, .. }
        | IncrementalKind::Atr { period, .. }
        | IncrementalKind::Mfi { period, .. } => [*period, 0, 0, 0, 0],
        IncrementalKind::Macd {
            slow_period,
            signal_period,
            ..
        } => {
            let line = slow_period.saturating_sub(1);
            let signal = line.saturating_add(signal_period.saturating_sub(1));
            [line, signal, signal, 0, 0]
        }
        IncrementalKind::Stochastic {
            k_period, d_period, ..
        } => [
            k_period.saturating_sub(1),
            k_period.saturating_add(*d_period).saturating_sub(2),
            0,
            0,
            0,
        ],
        IncrementalKind::Volume { period, .. } => [0, period.saturating_sub(1), 0, 0, 0],
        IncrementalKind::SqueezeMomentum {
            bb_period,
            kc_period,
            ..
        } => {
            let start = squeeze_window_width(*bb_period, *kc_period).saturating_sub(1);
            [start, start, 0, 0, 0]
        }
        IncrementalKind::Vwap { .. }
        | IncrementalKind::Twap { .. }
        | IncrementalKind::Obv { .. }
        | IncrementalKind::VwapBands { .. } => [0; MAX_OUTPUTS],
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
    fn vwma_weights_the_window_and_falls_back_for_missing_or_zero_volume() {
        assert_eq!(
            vwma(&[10.0, 20.0, 30.0], &[1.0, 2.0, 3.0], 2),
            vec![None, Some(50.0 / 3.0), Some(130.0 / 5.0)]
        );
        assert_eq!(
            vwma(&[10.0, 20.0, 30.0], &[], 2),
            vec![None, Some(15.0), Some(25.0)]
        );
        assert_eq!(
            vwma(&[10.0, 20.0, 30.0], &[0.0, 0.0, 0.0], 2),
            vec![None, Some(15.0), Some(25.0)]
        );
    }

    #[test]
    fn donchian_reports_rolling_high_low_and_midpoint() {
        let points = donchian(&[3.0, 5.0, 4.0, 8.0], &[1.0, 2.0, 2.5, 6.0], 3);
        assert_eq!(points[0].upper, None);
        assert_eq!(
            points[2],
            DonchianPoint {
                upper: Some(5.0),
                middle: Some(3.0),
                lower: Some(1.0),
            }
        );
        assert_eq!(
            points[3],
            DonchianPoint {
                upper: Some(8.0),
                middle: Some(5.0),
                lower: Some(2.0),
            }
        );
    }

    #[test]
    fn pivot_points_use_the_previous_utc_session_without_lookahead() {
        let points = pivot_points(
            &[0, 3_600, 86_400, 90_000],
            &[10.0, 11.0, 12.0, 13.0],
            &[12.0, 14.0, 15.0, 16.0],
            &[8.0, 9.0, 10.0, 11.0],
            &[11.0, 13.0, 14.0, 15.0],
            PivotKind::Standard,
        );
        assert_eq!(points[0], PivotPoint::default());
        assert_eq!(points[1], PivotPoint::default());
        let point = points[2];
        let expected = [35.0 / 3.0, 46.0 / 3.0, 28.0 / 3.0, 53.0 / 3.0, 17.0 / 3.0];
        for (actual, expected) in [
            point.pivot,
            point.resistance_1,
            point.support_1,
            point.resistance_2,
            point.support_2,
        ]
        .into_iter()
        .zip(expected)
        {
            assert!((actual.unwrap() - expected).abs() < 1e-12);
        }
        assert_eq!(points[3], point);

        for (kind, expected_pivot) in [
            (PivotKind::Fibonacci, 35.0 / 3.0),
            (PivotKind::Camarilla, 13.0),
            (PivotKind::Woodie, 12.0),
            (PivotKind::DeMark, 49.0 / 4.0),
        ] {
            let points = pivot_points(
                &[0, 3_600, 86_400],
                &[10.0, 11.0, 12.0],
                &[12.0, 14.0, 15.0],
                &[8.0, 9.0, 10.0],
                &[11.0, 13.0, 14.0],
                kind,
            );
            assert!((points[2].pivot.unwrap() - expected_pivot).abs() < 1e-12);
            assert!(
                points[2].resistance_1.is_some()
                    && points[2].support_1.is_some()
                    && points[2].resistance_2.is_some()
                    && points[2].support_2.is_some()
            );
        }
    }

    #[test]
    fn ichimoku_reports_conventional_warmups_and_aligned_lagging_close() {
        let highs = (0..60).map(|value| value as f64 + 10.0).collect::<Vec<_>>();
        let lows = (0..60).map(|value| value as f64).collect::<Vec<_>>();
        let closes = (0..60).map(|value| value as f64 + 0.5).collect::<Vec<_>>();
        let points = ichimoku(&highs, &lows, &closes);

        assert!(points[..8].iter().all(|point| point.conversion.is_none()));
        assert!(points[..25].iter().all(|point| point.base.is_none()));
        assert!(points[..25].iter().all(|point| point.leading_a.is_none()));
        assert!(points[..51].iter().all(|point| point.leading_b.is_none()));
        assert!(points.iter().all(|point| point.lagging.is_some()));
        assert_eq!(points[8].conversion, Some(9.0));
        assert_eq!(points[25].base, Some(17.5));
        assert_eq!(points[25].leading_a, Some(21.75));
        assert_eq!(points[51].leading_b, Some(30.5));
        assert_eq!(points[59].lagging, Some(59.5));
    }

    #[test]
    fn cci_uses_typical_price_and_zero_for_flat_deviation() {
        let values = [1.0, 2.0, 3.0, 4.0];
        let points = cci(&values, &values, &values, 3);
        assert_eq!(points[..2], [None, None]);
        assert!((points[2].unwrap() - 100.0).abs() < 1e-12);
        assert!((points[3].unwrap() - 100.0).abs() < 1e-12);
        assert_eq!(
            cci(&[5.0, 5.0, 5.0], &[5.0, 5.0, 5.0], &[5.0, 5.0, 5.0], 3),
            vec![None, None, Some(0.0)]
        );
    }

    #[test]
    fn stochastic_rsi_warms_up_both_windows_and_normalizes_the_range() {
        let values = (0..12).map(|index| index as f64).collect::<Vec<_>>();
        let points = stochastic_rsi(&values, 3, 3);
        assert!(points[..5].iter().all(Option::is_none));
        assert_eq!(points[5], Some(0.0));
        assert!(points[6..].iter().all(|value| *value == Some(0.0)));
        assert!(stochastic_rsi(&values, 0, 3).iter().all(Option::is_none));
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
    fn indexed_atr_matches_dense_formula_resets_on_gaps_and_repairs_from_checkpoints() {
        let period = NonZeroUsize::new(14).expect("period");
        let mut samples = (0..5_000)
            .map(|index| {
                let close = 100.0 + index as f64 * 0.02;
                Some(AtrSample {
                    high: close + 1.0,
                    low: close - 0.75,
                    close,
                })
            })
            .collect::<Vec<_>>();
        let highs = samples
            .iter()
            .map(|sample| sample.expect("dense").high)
            .collect::<Vec<_>>();
        let lows = samples
            .iter()
            .map(|sample| sample.expect("dense").low)
            .collect::<Vec<_>>();
        let closes = samples
            .iter()
            .map(|sample| sample.expect("dense").close)
            .collect::<Vec<_>>();
        let expected = atr(&highs, &lows, &closes, period.get());
        let mut output = vec![None; samples.len()];
        let mut state = IncrementalAtrState::new(period);
        state.rebuild_from_indexed(
            samples.len(),
            0,
            |index| samples[index],
            |index, value| output[index] = value,
        );
        assert_eq!(output, expected);

        let tail = samples.len() - 1;
        let mut changed = samples[tail].expect("tail");
        changed.high += 2.0;
        samples[tail] = Some(changed);
        state.rebuild_from_indexed(samples.len(), tail, |index| samples[index], |_, _| {});
        assert_eq!(state.last_work_rows(), 1);

        let repaired = 2_500;
        let mut changed = samples[repaired].expect("repair");
        changed.low -= 3.0;
        samples[repaired] = Some(changed);
        state.rebuild_from_indexed(samples.len(), repaired, |index| samples[index], |_, _| {});
        assert!(state.last_work_rows() >= samples.len() - repaired);
        assert!(state.last_work_rows() < samples.len() - repaired + CHECKPOINT_INTERVAL);
        assert!(state.runtime_bytes() < samples.len() * std::mem::size_of::<AtrState>());

        let short = [
            Some(AtrSample {
                high: 2.0,
                low: 1.0,
                close: 1.5,
            }),
            Some(AtrSample {
                high: 3.0,
                low: 2.0,
                close: 2.5,
            }),
            Some(AtrSample {
                high: 4.0,
                low: 3.0,
                close: 3.5,
            }),
            None,
            Some(AtrSample {
                high: 11.0,
                low: 10.0,
                close: 10.5,
            }),
            Some(AtrSample {
                high: 12.0,
                low: 11.0,
                close: 11.5,
            }),
            Some(AtrSample {
                high: 13.0,
                low: 12.0,
                close: 12.5,
            }),
        ];
        let mut output = vec![None; short.len()];
        let mut state = IncrementalAtrState::new(NonZeroUsize::new(2).expect("period"));
        state.rebuild_from_indexed(
            short.len(),
            0,
            |index| short[index],
            |index, value| output[index] = value,
        );
        assert!(output[2].is_some());
        assert_eq!(output[3], None);
        assert_eq!(output[4], None);
        assert_eq!(output[5], None);
        assert!(output[6].is_some());
    }

    #[test]
    fn indexed_vwap_matches_dense_formula_tracks_sessions_and_keeps_tail_work_bounded() {
        let mut samples = (0..5_000)
            .map(|index| {
                let close = 100.0 + index as f64 * 0.01;
                Some(VwapSample {
                    time_unix_seconds: 1_700_000_000 + index as i64 * 60,
                    high: close + 0.5,
                    low: close - 0.5,
                    close,
                    volume: Some(10.0 + (index % 7) as f64),
                })
            })
            .collect::<Vec<_>>();
        let times = samples
            .iter()
            .map(|sample| sample.expect("dense").time_unix_seconds)
            .collect::<Vec<_>>();
        let highs = samples
            .iter()
            .map(|sample| sample.expect("dense").high)
            .collect::<Vec<_>>();
        let lows = samples
            .iter()
            .map(|sample| sample.expect("dense").low)
            .collect::<Vec<_>>();
        let closes = samples
            .iter()
            .map(|sample| sample.expect("dense").close)
            .collect::<Vec<_>>();
        let volumes = samples
            .iter()
            .map(|sample| sample.expect("dense").volume.expect("volume"))
            .collect::<Vec<_>>();
        let expected = vwap(&times, &highs, &lows, &closes, &volumes);
        let mut output = vec![None; samples.len()];
        let mut state = IncrementalVwapState::new();
        state.rebuild_from_indexed(
            samples.len(),
            0,
            |index| samples[index],
            |index, value| output[index] = value,
        );
        assert_eq!(output, expected);

        let tail = samples.len() - 1;
        let mut changed = samples[tail].expect("tail");
        changed.volume = Some(100.0);
        samples[tail] = Some(changed);
        state.rebuild_from_indexed(samples.len(), tail, |index| samples[index], |_, _| {});
        assert_eq!(state.last_work_rows(), 1);

        let repaired = 2_500;
        samples[repaired] = None;
        state.rebuild_from_indexed(samples.len(), repaired, |index| samples[index], |_, _| {});
        assert!(state.last_work_rows() >= samples.len() - repaired);
        assert!(state.last_work_rows() < samples.len() - repaired + CHECKPOINT_INTERVAL);
        assert!(state.runtime_bytes() < samples.len() * std::mem::size_of::<VwapState>());

        let short = [
            Some(VwapSample {
                time_unix_seconds: 86_400,
                high: 11.0,
                low: 9.0,
                close: 10.0,
                volume: Some(2.0),
            }),
            None,
            Some(VwapSample {
                time_unix_seconds: 86_460,
                high: 21.0,
                low: 19.0,
                close: 20.0,
                volume: Some(1.0),
            }),
            Some(VwapSample {
                time_unix_seconds: 172_800,
                high: 31.0,
                low: 29.0,
                close: 30.0,
                volume: None,
            }),
        ];
        let mut output = vec![None; short.len()];
        let mut state = IncrementalVwapState::new();
        state.rebuild_from_indexed(
            short.len(),
            0,
            |index| short[index],
            |index, value| output[index] = value,
        );
        assert_eq!(output, vec![Some(10.0), None, Some(20.0), Some(30.0)]);
    }

    #[test]
    fn indexed_rsi_matches_dense_formula_resets_on_gaps_and_repairs_from_checkpoints() {
        let period = NonZeroUsize::new(14).expect("period");
        let mut samples = (0..5_000)
            .map(|index| Some(100.0 + (index as f64 * 0.03).sin() * 4.0))
            .collect::<Vec<_>>();
        let dense = samples
            .iter()
            .map(|sample| sample.expect("dense"))
            .collect::<Vec<_>>();
        let expected = rsi(&dense, period.get());
        let mut output = vec![None; samples.len()];
        let mut state = IncrementalRsiState::new(period);
        state.rebuild_from_indexed(
            samples.len(),
            0,
            |index| samples[index],
            |index, value| output[index] = value,
        );
        assert_eq!(output, expected);

        let tail = samples.len() - 1;
        samples[tail] = Some(samples[tail].expect("tail") + 5.0);
        state.rebuild_from_indexed(
            samples.len(),
            tail,
            |index| samples[index],
            |index, value| output[index] = value,
        );
        assert_eq!(state.last_work_rows(), 1);
        let dense = samples
            .iter()
            .map(|sample| sample.expect("dense after tail repair"))
            .collect::<Vec<_>>();
        assert_eq!(output, rsi(&dense, period.get()));

        let repaired = 2_500;
        samples[repaired] = Some(samples[repaired].expect("repair") - 7.0);
        state.rebuild_from_indexed(
            samples.len(),
            repaired,
            |index| samples[index],
            |index, value| output[index] = value,
        );
        assert!(state.last_work_rows() >= samples.len() - repaired);
        assert!(state.last_work_rows() < samples.len() - repaired + CHECKPOINT_INTERVAL);
        let dense = samples
            .iter()
            .map(|sample| sample.expect("dense after historical repair"))
            .collect::<Vec<_>>();
        assert_eq!(output, rsi(&dense, period.get()));

        let short = [
            Some(1.0),
            Some(2.0),
            Some(3.0),
            None,
            Some(10.0),
            Some(11.0),
            Some(12.0),
        ];
        let mut output = vec![None; short.len()];
        let mut state = IncrementalRsiState::new(NonZeroUsize::new(2).expect("period"));
        state.rebuild_from_indexed(
            short.len(),
            0,
            |index| short[index],
            |index, value| output[index] = value,
        );
        assert_eq!(output[3], None);
        assert_eq!(output[4], None);
        assert_eq!(output[5], None);
        assert!(output[6].is_some());
    }

    #[test]
    fn indexed_macd_matches_dense_formula_resets_on_gaps_and_keeps_tail_work_constant() {
        let fast = NonZeroUsize::new(12).expect("fast");
        let slow = NonZeroUsize::new(26).expect("slow");
        let signal = NonZeroUsize::new(9).expect("signal");
        let mut samples = (0..5_000)
            .map(|index| Some(100.0 + (index as f64 * 0.02).sin() * 8.0))
            .collect::<Vec<_>>();
        let dense = samples
            .iter()
            .map(|sample| sample.expect("dense"))
            .collect::<Vec<_>>();
        let expected = macd(&dense, fast.get(), slow.get(), signal.get());
        let mut output = vec![
            MacdPoint {
                macd: None,
                signal: None,
                histogram: None,
            };
            samples.len()
        ];
        let mut state = IncrementalMacdState::new(fast, slow, signal);
        state.rebuild_from_indexed(
            samples.len(),
            0,
            |index| samples[index],
            |index, value| output[index] = value,
        );
        assert_eq!(output, expected);

        let tail = samples.len() - 1;
        samples[tail] = Some(samples[tail].expect("tail") + 5.0);
        state.rebuild_from_indexed(
            samples.len(),
            tail,
            |index| samples[index],
            |index, value| output[index] = value,
        );
        assert_eq!(state.last_work_rows(), 1);
        let dense = samples
            .iter()
            .map(|sample| sample.expect("dense after tail repair"))
            .collect::<Vec<_>>();
        assert_eq!(output, macd(&dense, fast.get(), slow.get(), signal.get()));

        let repaired = 2_500;
        samples[repaired] = Some(samples[repaired].expect("repair") - 7.0);
        state.rebuild_from_indexed(
            samples.len(),
            repaired,
            |index| samples[index],
            |index, value| output[index] = value,
        );
        assert!(state.last_work_rows() >= samples.len() - repaired);
        assert!(state.last_work_rows() < samples.len() - repaired + CHECKPOINT_INTERVAL);
        let dense = samples
            .iter()
            .map(|sample| sample.expect("dense after historical repair"))
            .collect::<Vec<_>>();
        assert_eq!(output, macd(&dense, fast.get(), slow.get(), signal.get()));

        let mut gap_output = Vec::new();
        let gap = [
            Some(1.0),
            Some(2.0),
            Some(3.0),
            None,
            Some(10.0),
            Some(11.0),
        ];
        let mut state = IncrementalMacdState::new(
            NonZeroUsize::new(2).expect("fast"),
            NonZeroUsize::new(3).expect("slow"),
            NonZeroUsize::new(2).expect("signal"),
        );
        state.rebuild_from_indexed(
            gap.len(),
            0,
            |index| gap[index],
            |_, point| gap_output.push(point),
        );
        assert_eq!(gap_output[3].macd, None);
        assert_eq!(gap_output[4].macd, None);
        assert_eq!(gap_output[5].macd, None);
    }

    #[test]
    fn indexed_stochastic_matches_dense_formula_resets_gaps_and_bounds_repairs() {
        let k_period = NonZeroUsize::new(14).expect("k");
        let d_period = NonZeroUsize::new(3).expect("d");
        let mut samples = (0..5_000)
            .map(|index| {
                let close = 100.0 + (index as f64 * 0.04).sin() * 5.0;
                Some(StochasticSample {
                    high: close + 1.0,
                    low: close - 1.0,
                    close,
                })
            })
            .collect::<Vec<_>>();
        let highs = samples
            .iter()
            .map(|sample| sample.expect("dense").high)
            .collect::<Vec<_>>();
        let lows = samples
            .iter()
            .map(|sample| sample.expect("dense").low)
            .collect::<Vec<_>>();
        let closes = samples
            .iter()
            .map(|sample| sample.expect("dense").close)
            .collect::<Vec<_>>();
        let expected = stochastic(&highs, &lows, &closes, k_period.get(), d_period.get());
        let mut output = vec![StochasticPoint { k: None, d: None }; samples.len()];
        let mut state = IncrementalStochasticState::new(k_period, d_period);
        state.rebuild_from_indexed(
            samples.len(),
            0,
            |index| samples[index],
            |index, value| output[index] = value,
        );
        assert_eq!(output, expected);

        let tail = samples.len() - 1;
        let mut changed = samples[tail].expect("tail");
        changed.close += 2.0;
        samples[tail] = Some(changed);
        state.rebuild_from_indexed(
            samples.len(),
            tail,
            |index| samples[index],
            |index, value| output[index] = value,
        );
        assert_eq!(state.last_work_rows(), 1);
        let highs = samples
            .iter()
            .map(|sample| sample.expect("dense tail").high)
            .collect::<Vec<_>>();
        let lows = samples
            .iter()
            .map(|sample| sample.expect("dense tail").low)
            .collect::<Vec<_>>();
        let closes = samples
            .iter()
            .map(|sample| sample.expect("dense tail").close)
            .collect::<Vec<_>>();
        assert_eq!(
            output,
            stochastic(&highs, &lows, &closes, k_period.get(), d_period.get())
        );

        let repaired = 2_500;
        samples[repaired] = None;
        state.rebuild_from_indexed(
            samples.len(),
            repaired,
            |index| samples[index],
            |index, value| output[index] = value,
        );
        assert!(state.last_work_rows() >= samples.len() - repaired);
        assert!(
            state.last_work_rows()
                < samples.len() - repaired + CHECKPOINT_INTERVAL + d_period.get()
        );
        let mut expected = vec![StochasticPoint { k: None, d: None }; samples.len()];
        let mut fresh = IncrementalStochasticState::new(k_period, d_period);
        fresh.rebuild_from_indexed(
            samples.len(),
            0,
            |index| samples[index],
            |index, value| expected[index] = value,
        );
        assert_eq!(output, expected);
    }

    #[test]
    fn indexed_stochastic_tail_gap_repair_restores_the_pre_gap_d_window() {
        let k_period = NonZeroUsize::new(2).expect("k");
        let d_period = NonZeroUsize::new(3).expect("d");
        let dense = (0..8)
            .map(|index| {
                let close = 10.0 + index as f64;
                StochasticSample {
                    high: close + 1.0,
                    low: close - 1.0,
                    close,
                }
            })
            .collect::<Vec<_>>();
        let mut samples = dense.iter().copied().map(Some).collect::<Vec<_>>();
        let tail = samples.len() - 1;
        samples[tail] = None;
        let mut output = vec![StochasticPoint { k: None, d: None }; samples.len()];
        let mut state = IncrementalStochasticState::new(k_period, d_period);
        state.rebuild_from_indexed(
            samples.len(),
            0,
            |index| samples[index],
            |index, value| output[index] = value,
        );
        assert_eq!(output[tail], StochasticPoint { k: None, d: None });

        samples[tail] = Some(dense[tail]);
        state.rebuild_from_indexed(
            samples.len(),
            tail,
            |index| samples[index],
            |index, value| output[index] = value,
        );
        assert_eq!(state.last_work_rows(), 1);

        let highs = dense.iter().map(|sample| sample.high).collect::<Vec<_>>();
        let lows = dense.iter().map(|sample| sample.low).collect::<Vec<_>>();
        let closes = dense.iter().map(|sample| sample.close).collect::<Vec<_>>();
        let expected = stochastic(&highs, &lows, &closes, k_period.get(), d_period.get());
        assert_eq!(output[tail], expected[tail]);
    }

    #[test]
    fn indexed_stochastic_d_period_does_not_preallocate_unbounded_memory() {
        let k_period = NonZeroUsize::new(2).expect("k");
        let d_period = NonZeroUsize::new(usize::MAX).expect("d");
        let samples = (0..4)
            .map(|index| {
                let close = 10.0 + index as f64;
                Some(StochasticSample {
                    high: close + 1.0,
                    low: close - 1.0,
                    close,
                })
            })
            .collect::<Vec<_>>();
        let mut state = IncrementalStochasticState::new(k_period, d_period);
        let mut output = vec![StochasticPoint { k: None, d: None }; samples.len()];
        state.rebuild_from_indexed(
            samples.len(),
            0,
            |index| samples[index],
            |index, point| output[index] = point,
        );
        assert!(output.iter().all(|point| point.d.is_none()));
        assert!(state.runtime_bytes() < 1_024);
    }

    #[test]
    fn bollinger_uses_population_deviation() {
        let b = bollinger(&[1.0, 2.0, 3.0], 3, 2.0);
        assert_eq!(b[1].middle, None);
        assert_eq!(b[2].middle, Some(2.0));
        assert!((b[2].upper.unwrap() - 3.632993161855452).abs() < 1e-12);
        assert!((b[2].lower.unwrap() - 0.367006838144548).abs() < 1e-12);
    }

    #[test]
    fn rsi_follows_wilder_smoothing() {
        // changes: +2, -1, +2, -1 → seed (period 2): gain 2/2 = 1.0, loss 1/2 = 0.5 → RS 2 → 66.67
        let r = rsi(&[1.0, 3.0, 2.0, 4.0, 3.0], 2);
        assert_eq!(r[0], None);
        assert_eq!(r[1], None);
        assert!((r[2].unwrap() - 200.0 / 3.0).abs() < 1e-9);
        // next change +2: gain (1.0 + 2) / 2 = 1.5, loss (0.5 + 0) / 2 = 0.25 → RS 6 → 85.714
        assert!((r[3].unwrap() - 600.0 / 7.0).abs() < 1e-9);
    }

    #[test]
    fn rsi_is_100_on_a_monotonic_rise_and_50_when_flat() {
        let up = rsi(&[1.0, 2.0, 3.0, 4.0, 5.0], 2);
        assert_eq!(up[2], Some(100.0));
        let flat = rsi(&[7.0, 7.0, 7.0, 7.0], 2);
        assert_eq!(flat[2], Some(50.0));
    }

    #[test]
    fn macd_lines_up_with_the_emas() {
        let values = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let points = macd(&values, 2, 3, 2);
        let fast = ema(&values, 2);
        let slow = ema(&values, 3);
        // First macd value where both emas exist (index 2); signal needs two macd values (index 3).
        assert_eq!(points[1].macd, None);
        assert!((points[2].macd.unwrap() - (fast[2].unwrap() - slow[2].unwrap())).abs() < 1e-12);
        assert_eq!(points[2].signal, None);
        let expected_signal = (points[2].macd.unwrap() + points[3].macd.unwrap()) / 2.0;
        assert!((points[3].signal.unwrap() - expected_signal).abs() < 1e-12);
        assert!(
            (points[3].histogram.unwrap() - (points[3].macd.unwrap() - expected_signal)).abs()
                < 1e-12
        );
    }

    #[test]
    fn stochastic_hits_the_extremes_and_carries_flat_windows() {
        let highs = [2.0, 3.0, 4.0, 4.0, 4.0];
        let lows = [1.0, 2.0, 3.0, 4.0, 4.0];
        let closes = [1.5, 2.0, 4.0, 4.0, 4.0];
        let s = stochastic(&highs, &lows, &closes, 2, 2);
        // i=1: C mid-window → 50; i=2: C at the window high → 100.
        assert_eq!(s[1].k, Some(50.0));
        assert_eq!(s[2].k, Some(100.0));
        // i=3: window high 4 / low 3, C at the high → 100; i=4: flat window carries it.
        assert_eq!(s[3].k, Some(100.0));
        assert_eq!(s[4].k, Some(100.0));
        // %D is the 2-SMA of %K once the trailing window is fully inside valid %K (i >= k+d-2).
        assert_eq!(s[1].d, None);
        assert_eq!(s[2].d, Some(75.0));
        assert_eq!(s[3].d, Some(100.0));
    }

    #[test]
    fn atr_of_a_constant_range_is_that_range() {
        // closes = highs keeps the previous close inside every bar, so TR = H - L = 1.
        let highs = [2.0, 3.0, 4.0, 5.0, 6.0];
        let lows = [1.0, 2.0, 3.0, 4.0, 5.0];
        let closes = [2.0, 3.0, 4.0, 5.0, 6.0];
        let a = atr(&highs, &lows, &closes, 2);
        assert_eq!(a[1], None);
        assert!((a[2].unwrap() - 1.0).abs() < 1e-12);
        assert!((a[4].unwrap() - 1.0).abs() < 1e-12);
        // A gap bar lifts TR through |H - prevC|.
        let gapped = atr(&[2.0, 10.0], &[1.0, 9.0], &[1.5, 9.5], 1);
        assert!((gapped[1].unwrap() - 8.5).abs() < 1e-12);
    }

    #[test]
    fn keltner_uses_ema_center_and_atr_envelope() {
        let highs = [11.0, 12.0, 14.0, 15.0];
        let lows = [9.0, 10.0, 11.0, 12.0];
        let closes = [10.0, 11.0, 13.0, 14.0];
        let points = keltner(&highs, &lows, &closes, 2, 2.0);
        assert!(points[1].middle.is_none());
        let center = ema(&closes, 2)[2].expect("EMA warmup");
        let range = atr(&highs, &lows, &closes, 2)[2].expect("ATR warmup");
        assert_eq!(points[2].middle, Some(center));
        assert_eq!(points[2].upper, Some(center + range * 2.0));
        assert_eq!(points[2].lower, Some(center - range * 2.0));
    }

    #[test]
    fn adx_dmi_seeds_directional_values_then_adx() {
        let highs = [10.0, 12.0, 14.0, 13.0, 15.0, 16.0];
        let lows = [8.0, 9.0, 11.0, 10.0, 12.0, 13.0];
        let closes = [9.0, 11.0, 13.0, 11.0, 14.0, 15.0];
        let points = adx_dmi(&highs, &lows, &closes, 2);
        assert!(points[1].plus_di.is_none());
        assert!(points[2].plus_di.is_some());
        assert!(points[2].minus_di.is_some());
        assert!(points[2].adx.is_none());
        assert!(points[3].adx.is_some());
        assert!(points.iter().skip(2).all(|point| {
            point
                .plus_di
                .is_some_and(|value| (0.0..=100.0).contains(&value))
                && point
                    .minus_di
                    .is_some_and(|value| (0.0..=100.0).contains(&value))
        }));
    }

    #[test]
    fn parabolic_sar_reverses_and_stays_inside_prior_extremes() {
        let highs = [10.0, 11.0, 12.0, 9.0, 8.0, 10.0];
        let lows = [8.0, 9.0, 10.0, 7.0, 6.0, 8.0];
        let values = parabolic_sar(&highs, &lows);
        assert_eq!(values[0], Some(8.0));
        assert!(values.iter().all(|value| value.is_some_and(f64::is_finite)));
        assert!(values[3].unwrap() >= highs[2]);
    }

    #[test]
    fn supertrend_warms_up_with_atr_and_stays_finite() {
        let closes = [10.0, 11.0, 12.0, 11.0, 13.0, 14.0];
        let highs = closes.iter().map(|value| value + 1.0).collect::<Vec<_>>();
        let lows = closes.iter().map(|value| value - 1.0).collect::<Vec<_>>();
        let values = supertrend(&highs, &lows, &closes, 2, 3.0);
        assert!(values[1].is_none());
        assert!(
            values[2..]
                .iter()
                .all(|value| value.is_some_and(f64::is_finite))
        );
    }

    #[test]
    fn vwap_weights_by_volume_and_resets_each_utc_day() {
        // Day 0: tp 10 @ vol 1, tp 20 @ vol 3 → (10 + 60) / 4 = 17.5; day 1 restarts at tp 30.
        let times = [0, 3_600, 86_400];
        let highs = [10.0, 20.0, 30.0];
        let lows = [10.0, 20.0, 30.0];
        let closes = [10.0, 20.0, 30.0];
        let volumes = [1.0, 3.0, 5.0];
        let v = vwap(&times, &highs, &lows, &closes, &volumes);
        assert!((v[0].unwrap() - 10.0).abs() < 1e-12);
        assert!((v[1].unwrap() - 17.5).abs() < 1e-12);
        assert!((v[2].unwrap() - 30.0).abs() < 1e-12);
        // Empty volume slice = unit weights (cumulative typical mean).
        let u = vwap(&times[..2], &highs[..2], &lows[..2], &closes[..2], &[]);
        assert!((u[1].unwrap() - 15.0).abs() < 1e-12);
    }

    #[test]
    fn vwap_bands_reset_by_month_and_match_weighted_reference() {
        let points = vwap_bands(
            &[1_704_067_200, 1_704_153_600, 1_706_745_600], // 2024-01-01, Jan-02, Feb-01
            &[10.0, 14.0, 20.0],
            &[10.0, 14.0, 20.0],
            &[10.0, 14.0, 20.0],
            &[1.0, 3.0, 2.0],
            VwapBandsOptions {
                reset: VwapReset::Monthly,
                standard_deviation: 1.0,
                percent: 10.0,
            },
        );
        assert_eq!(points[0].basis, Some(10.0));
        assert_eq!(points[1].basis, Some(13.0));
        assert_eq!(points[2].basis, Some(20.0));
        assert!((points[1].standard_upper.unwrap() - (13.0 + 3.0_f64.sqrt())).abs() < 1e-12);
        assert!((points[1].standard_lower.unwrap() - (13.0 - 3.0_f64.sqrt())).abs() < 1e-12);
        assert_eq!(points[2].percent_upper, Some(22.0));
        assert_eq!(points[2].percent_lower, Some(18.0));
    }

    #[test]
    fn obv_uses_current_volume_and_direction() {
        assert_eq!(
            obv(&[10.0, 12.0, 11.0, 11.0, 13.0], &[4.0, 5.0, 3.0, -2.0, 7.0]),
            vec![Some(0.0), Some(5.0), Some(2.0), Some(2.0), Some(9.0)]
        );
    }

    #[test]
    fn cmf_weights_close_location_by_volume() {
        let values = cmf(
            &[12.0, 14.0, 13.0],
            &[8.0, 10.0, 9.0],
            &[10.0, 13.0, 10.0],
            &[2.0, 4.0, 2.0],
            2,
        );
        assert_eq!(values[0], None);
        assert!((values[1].unwrap() - (1.0 / 3.0)).abs() < 1e-12);
        assert!((values[2].unwrap() - (1.0 / 6.0)).abs() < 1e-12);
    }

    #[test]
    fn mfi_uses_directional_money_flow_windows() {
        let values = mfi(
            &[10.0, 11.0, 12.0, 11.0],
            &[10.0, 11.0, 12.0, 11.0],
            &[10.0, 11.0, 12.0, 11.0],
            &[1.0, 2.0, 3.0, 4.0],
            2,
        );
        assert_eq!(values[0], None);
        assert_eq!(values[1], None);
        assert_eq!(values[2], Some(100.0));
        assert!((values[3].unwrap() - (100.0 - 100.0 / (1.0 + 36.0 / 44.0))).abs() < 1e-12);
    }

    #[test]
    fn twap_averages_typical_price_and_resets_per_period() {
        let times = [0, 3_600, 7_200, 86_400, 90_000];
        let highs = [12.0, 22.0, 32.0, 42.0, 52.0];
        let lows = [8.0, 18.0, 28.0, 38.0, 48.0];
        let closes = [10.0, 20.0, 30.0, 40.0, 50.0];
        let values = twap(&times, &highs, &lows, &closes, VwapReset::Session);
        assert_eq!(
            values,
            vec![Some(10.0), Some(15.0), Some(20.0), Some(40.0), Some(45.0)]
        );
    }

    #[test]
    fn squeeze_momentum_detects_compression_and_directional_momentum() {
        // 30 bars: first 18 tight range (high volatility earlier would keep KC wider than BB ->
        // squeeze ON), then breakout upward -> positive momentum and squeeze OFF.
        let mut highs = Vec::with_capacity(30);
        let mut lows = Vec::with_capacity(30);
        let mut closes = Vec::with_capacity(30);
        for i in 0..30 {
            if i < 18 {
                let c = 100.0 + if i % 2 == 0 { 0.05 } else { -0.05 };
                // Wide wicks inflate KC true range while closes stay super tight (BB narrow).
                highs.push(c + 3.0);
                lows.push(c - 3.0);
                closes.push(c);
            } else {
                let step = (i - 17) as f64;
                let c = 100.0 + step * 4.0;
                highs.push(c + 0.5);
                lows.push(c - 0.5);
                closes.push(c);
            }
        }
        let points = squeeze_momentum(&highs, &lows, &closes, 5, 2.0, 5, 1.5);
        assert!(points[..8].iter().all(|p| p.momentum.is_none()));
        assert_eq!(points[15].squeeze_on, Some(true));
        assert_eq!(points[29].squeeze_on, Some(false));
        assert!(points[29].momentum.unwrap() > 0.0);

        let times: Vec<i64> = (0..30).map(|i| i * 60).collect();
        let mut state = IncrementalState::squeeze_momentum(5, 2.0, 5, 1.5);
        state.rebuild_from(
            IndicatorInput {
                times: &times,
                open: &closes,
                high: &highs,
                low: &lows,
                close: &closes,
                volume: &[],
            },
            0,
        );
        let flags = state.squeeze_flags().expect("squeeze flags");
        assert_eq!(flags[15 - state.output_from(1)], 1);
        assert_eq!(flags[29 - state.output_from(1)], 2);
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum TestKind {
        Sma,
        Ema,
        Vwma,
        Cci,
        StochasticRsi,
        Donchian,
        PivotPoints,
        Keltner,
        AdxDmi,
        ParabolicSar,
        SuperTrend,
        Ichimoku,
        Bollinger,
        Rsi,
        Macd,
        Stochastic,
        Atr,
        Vwap,
        VwapBands,
        Twap,
        SqueezeMomentum,
        Obv,
        RelativeVolume,
        Cmf,
        Mfi,
        Volume,
    }

    fn expected(kind: TestKind, input: IndicatorInput<'_>) -> Vec<Vec<Option<f64>>> {
        match kind {
            TestKind::Sma => vec![sma(input.close, 5)],
            TestKind::Ema => vec![ema(input.close, 5)],
            TestKind::Vwma => vec![vwma(input.close, input.volume, 5)],
            TestKind::Cci => vec![cci(input.high, input.low, input.close, 5)],
            TestKind::StochasticRsi => vec![stochastic_rsi(input.close, 5, 5)],
            TestKind::Donchian => {
                let points = donchian(input.high, input.low, 5);
                vec![
                    points.iter().map(|point| point.upper).collect(),
                    points.iter().map(|point| point.middle).collect(),
                    points.iter().map(|point| point.lower).collect(),
                ]
            }
            TestKind::PivotPoints => {
                let points = pivot_points(
                    input.times,
                    input.open,
                    input.high,
                    input.low,
                    input.close,
                    PivotKind::Standard,
                );
                vec![
                    points.iter().map(|point| point.pivot).collect(),
                    points.iter().map(|point| point.resistance_1).collect(),
                    points.iter().map(|point| point.support_1).collect(),
                    points.iter().map(|point| point.resistance_2).collect(),
                    points.iter().map(|point| point.support_2).collect(),
                ]
            }
            TestKind::Keltner => {
                let points = keltner(input.high, input.low, input.close, 5, 2.0);
                vec![
                    points.iter().map(|point| point.upper).collect(),
                    points.iter().map(|point| point.middle).collect(),
                    points.iter().map(|point| point.lower).collect(),
                ]
            }
            TestKind::AdxDmi => {
                let points = adx_dmi(input.high, input.low, input.close, 5);
                vec![
                    points.iter().map(|point| point.plus_di).collect(),
                    points.iter().map(|point| point.minus_di).collect(),
                    points.iter().map(|point| point.adx).collect(),
                ]
            }
            TestKind::ParabolicSar => vec![parabolic_sar(input.high, input.low)],
            TestKind::SuperTrend => vec![supertrend(input.high, input.low, input.close, 5, 3.0)],
            TestKind::Ichimoku => {
                let points = ichimoku(input.high, input.low, input.close);
                vec![
                    points.iter().map(|point| point.conversion).collect(),
                    points.iter().map(|point| point.base).collect(),
                    points.iter().map(|point| point.leading_a).collect(),
                    points.iter().map(|point| point.leading_b).collect(),
                    points.iter().map(|point| point.lagging).collect(),
                ]
            }
            TestKind::Bollinger => {
                let points = bollinger(input.close, 5, 2.0);
                vec![
                    points.iter().map(|point| point.upper).collect(),
                    points.iter().map(|point| point.middle).collect(),
                    points.iter().map(|point| point.lower).collect(),
                ]
            }
            TestKind::Rsi => vec![rsi(input.close, 5)],
            TestKind::Macd => {
                let points = macd(input.close, 3, 6, 4);
                vec![
                    points.iter().map(|point| point.macd).collect(),
                    points.iter().map(|point| point.signal).collect(),
                    points.iter().map(|point| point.histogram).collect(),
                ]
            }
            TestKind::Stochastic => {
                let points = stochastic(input.high, input.low, input.close, 5, 3);
                vec![
                    points.iter().map(|point| point.k).collect(),
                    points.iter().map(|point| point.d).collect(),
                ]
            }
            TestKind::Atr => vec![atr(input.high, input.low, input.close, 5)],
            TestKind::Vwap => vec![vwap(
                input.times,
                input.high,
                input.low,
                input.close,
                input.volume,
            )],
            TestKind::VwapBands => {
                let points = vwap_bands(
                    input.times,
                    input.high,
                    input.low,
                    input.close,
                    input.volume,
                    VwapBandsOptions {
                        reset: VwapReset::Monthly,
                        standard_deviation: 1.0,
                        percent: 5.0,
                    },
                );
                vec![
                    points.iter().map(|point| point.basis).collect(),
                    points.iter().map(|point| point.standard_upper).collect(),
                    points.iter().map(|point| point.standard_lower).collect(),
                    points.iter().map(|point| point.percent_upper).collect(),
                    points.iter().map(|point| point.percent_lower).collect(),
                ]
            }
            TestKind::Twap => vec![twap(
                input.times,
                input.high,
                input.low,
                input.close,
                VwapReset::Session,
            )],
            TestKind::SqueezeMomentum => {
                let points = squeeze_momentum(input.high, input.low, input.close, 5, 2.0, 5, 1.5);
                vec![
                    points.iter().map(|point| point.momentum).collect(),
                    points
                        .iter()
                        .map(|point| point.squeeze_on.map(|_| 0.0))
                        .collect(),
                ]
            }
            TestKind::Obv => vec![obv(input.close, input.volume)],
            // Volume-only formulas receive source-aligned volume with whitespace masked.
            TestKind::RelativeVolume => vec![relative_volume(
                &input
                    .volume
                    .iter()
                    .zip(input.close)
                    .map(|(&volume, &close)| if close.is_finite() { volume } else { f64::NAN })
                    .collect::<Vec<_>>(),
                5,
            )],
            TestKind::Cmf => vec![cmf(input.high, input.low, input.close, input.volume, 5)],
            TestKind::Mfi => vec![mfi(input.high, input.low, input.close, input.volume, 5)],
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
            .filter(|&row| {
                let range = input.high[row].is_finite() && input.low[row].is_finite();
                match kind {
                    TestKind::ParabolicSar => range,
                    TestKind::Atr
                    | TestKind::AdxDmi
                    | TestKind::SuperTrend
                    | TestKind::Keltner
                    | TestKind::Vwap
                    | TestKind::VwapBands
                    | TestKind::Twap => range && input.close[row].is_finite(),
                    _ => input.close[row].is_finite(),
                }
            })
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
        gap_family_oracle(&[
            (TestKind::Ema, IncrementalState::ema(5)),
            (TestKind::Macd, IncrementalState::macd(3, 6, 4)),
            (TestKind::Keltner, IncrementalState::keltner(5, 2.0)),
        ]);
    }

    #[test]
    fn rsi_family_deleted_rows_oracle() {
        gap_family_oracle(&[
            (TestKind::Rsi, IncrementalState::rsi(5)),
            (
                TestKind::StochasticRsi,
                IncrementalState::stochastic_rsi(5, 5),
            ),
        ]);
    }

    #[test]
    fn atr_family_deleted_rows_oracle() {
        gap_family_oracle(&[
            (TestKind::Atr, IncrementalState::atr(5)),
            (TestKind::Keltner, IncrementalState::keltner(5, 2.0)),
            (TestKind::AdxDmi, IncrementalState::adx_dmi(5)),
            (TestKind::SuperTrend, IncrementalState::supertrend(5, 3.0)),
            (TestKind::ParabolicSar, IncrementalState::parabolic_sar()),
        ]);
    }

    #[test]
    fn cumulative_family_deleted_rows_oracle() {
        gap_family_oracle(&[
            (TestKind::Obv, IncrementalState::obv()),
            (TestKind::Vwap, IncrementalState::vwap()),
            (
                TestKind::VwapBands,
                IncrementalState::vwap_bands(VwapReset::Monthly, 1.0, 5.0),
            ),
            (TestKind::Twap, IncrementalState::twap(VwapReset::Session)),
        ]);
    }

    #[test]
    fn nan_correct_windows_recover_and_mfi_uses_last_valid_typical_price() {
        let high = [11.0, 12.0, 13.0, f64::NAN, 18.0, 16.0, 15.0, 14.0];
        let low = [9.0, 10.0, 11.0, f64::NAN, 16.0, 14.0, 13.0, 12.0];
        let close = [10.0, 11.0, 12.0, f64::NAN, 17.0, 15.0, 14.0, 13.0];
        let volume = [1.0; 8];
        let cci_values = cci(&high, &low, &close, 3);
        let donchian_values = donchian(&high, &low, 3);
        let mfi_values = mfi(&high, &low, &close, &volume, 3);
        for row in 3..6 {
            assert!(cci_values[row].unwrap().is_nan(), "CCI row {row}");
            assert!(
                donchian_values[row].upper.unwrap().is_nan(),
                "Donchian row {row}"
            );
            assert!(mfi_values[row].unwrap().is_nan(), "MFI row {row}");
        }
        let compact_high = [11.0, 12.0, 13.0, 18.0, 16.0, 15.0, 14.0];
        let compact_low = [9.0, 10.0, 11.0, 16.0, 14.0, 13.0, 12.0];
        let compact_close = [10.0, 11.0, 12.0, 17.0, 15.0, 14.0, 13.0];
        assert_eq!(
            cci_values[6],
            cci(&compact_high, &compact_low, &compact_close, 3)[5]
        );
        assert_eq!(
            donchian_values[6],
            donchian(&compact_high, &compact_low, 3)[5]
        );
        // The first flow window starting after the gap includes row 4. Its upward
        // direction compares typical 17 against the last valid 12, not NaN at row 3.
        assert_eq!(
            mfi_values[6],
            mfi(&compact_high, &compact_low, &compact_close, &volume[..7], 3)[5]
        );
    }

    #[test]
    fn window_kinds_blank_until_their_input_windows_clear() {
        let kinds = [
            TestKind::Sma,
            TestKind::Bollinger,
            TestKind::Stochastic,
            TestKind::Cmf,
            TestKind::Vwma,
        ];
        let lookback = |kind, output| match kind {
            TestKind::Stochastic if output == 0 => 4,
            TestKind::Stochastic => 6,
            _ => 4,
        };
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
    fn stochastic_flat_run_after_gap_carries_compacted_k() {
        for (period, previous, flat, carried) in [(5, 75.0, 8.0, 0.0), (14, 48.633, 12.0, 100.0)] {
            let len = period * 3 + 6;
            let mut high = vec![flat; len];
            let mut low = vec![flat; len];
            let mut close = vec![flat; len];
            for row in 0..period + 2 {
                high[row] = 12.0;
                low[row] = 8.0;
                close[row] = if row == period + 1 {
                    8.0 + previous * 0.04
                } else {
                    10.0
                };
            }
            let gap = period + 2;
            high[gap] = f64::NAN;
            low[gap] = f64::NAN;
            close[gap] = f64::NAN;
            let kept = (0..len).filter(|&row| row != gap).collect::<Vec<_>>();
            let compact_high = kept.iter().map(|&row| high[row]).collect::<Vec<_>>();
            let compact_low = kept.iter().map(|&row| low[row]).collect::<Vec<_>>();
            let compact_close = kept.iter().map(|&row| close[row]).collect::<Vec<_>>();
            let oracle = stochastic(&compact_high, &compact_low, &compact_close, period, 3);
            let dense = stochastic(&high, &low, &close, period, 3);
            let times = (0..len as i64).collect::<Vec<_>>();
            let volume = vec![1.0; len];
            let input = IndicatorInput {
                times: &times,
                open: &close,
                high: &high,
                low: &low,
                close: &close,
                volume: &volume,
            };
            let mut state = IncrementalState::stochastic(period, 3);
            state.rebuild_from(input, 0);
            let mut repaired = IncrementalState::stochastic(period, 3);
            let mut uninterrupted_high = high.clone();
            let mut uninterrupted_low = low.clone();
            let mut uninterrupted_close = close.clone();
            uninterrupted_high[gap] = 10.0;
            uninterrupted_low[gap] = 10.0;
            uninterrupted_close[gap] = 10.0;
            repaired.rebuild_from(
                IndicatorInput {
                    times: &times,
                    open: &uninterrupted_close,
                    high: &uninterrupted_high,
                    low: &uninterrupted_low,
                    close: &uninterrupted_close,
                    volume: &volume,
                },
                0,
            );
            repaired.rebuild_from(input, gap);
            for row in gap + period..len {
                let expected = oracle[row - 1];
                assert_eq!(expected.k, Some(carried));
                for (output, want, got) in [
                    (0, expected.k, dense[row].k),
                    (
                        1,
                        (row >= gap + period + 2).then_some(expected.d).flatten(),
                        dense[row].d,
                    ),
                ] {
                    assert!(
                        matches!((got.filter(|v| v.is_finite()), want), (None, None))
                            || got
                                .filter(|v| v.is_finite())
                                .zip(want)
                                .is_some_and(|(a, b)| (a - b).abs() < 1e-9),
                        "dense period {period} row {row} output {output}: {got:?} != {want:?}"
                    );
                    let actual = state.output(output)[row - state.output_from(output)];
                    assert!(
                        want.is_some_and(|expected| (actual - expected).abs() < 1e-9)
                            || (want.is_none() && actual.is_nan()),
                        "incremental period {period} row {row} output {output}: {actual} != {want:?}"
                    );
                    let corrected = repaired.output(output)[row - repaired.output_from(output)];
                    assert!(
                        want.is_some_and(|expected| (corrected - expected).abs() < 1e-9)
                            || (want.is_none() && corrected.is_nan()),
                        "correction period {period} row {row} output {output}: {corrected} != {want:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn zero_volume_cmf_gap_recovers() {
        let high = [12.0, 12.0, f64::NAN, 12.0, 12.0, 12.0, 12.0];
        let low = [8.0, 8.0, f64::NAN, 8.0, 8.0, 8.0, 8.0];
        let close = [10.0, 10.0, f64::NAN, 10.0, 10.0, 10.0, 10.0];
        let volume = [0.0; 7];
        let cmf_values = cmf(&high, &low, &close, &volume, 3);
        assert!(cmf_values[3].unwrap().is_nan());
        assert!(cmf_values[4].unwrap().is_nan());
        assert_eq!(cmf_values[5], Some(0.0));
    }

    #[test]
    fn sliding_window_states_match_dense_on_seeded_degenerate_series() {
        // Fixed seed, including long flat runs straddling the 1,024-row
        // checkpoint, near-flat and large prices, alternating moves, and
        // gaps. Check every physical row, not just the final recovered row.
        let window_kinds = [
            TestKind::Sma,
            TestKind::Vwma,
            TestKind::Cci,
            TestKind::StochasticRsi,
            TestKind::Donchian,
            TestKind::Ichimoku,
            TestKind::Bollinger,
            TestKind::Stochastic,
            TestKind::RelativeVolume,
            TestKind::Cmf,
            TestKind::Mfi,
            TestKind::Volume,
        ];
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
    fn stochastic_flat_carry_survives_sparse_checkpoint_repair() {
        let n = 2200;
        let period = 14;
        let gap = 1090;
        let mut high = vec![12.0; n];
        let mut low = vec![8.0; n];
        let mut close = vec![11.0; n];
        for row in gap + 1..n {
            high[row] = 10.0;
            low[row] = 10.0;
            close[row] = 10.0;
        }
        high[gap] = f64::NAN;
        low[gap] = f64::NAN;
        close[gap] = f64::NAN;
        let times = (0..n as i64).collect::<Vec<_>>();
        let volume = vec![1.0; n];
        let input = IndicatorInput {
            times: &times,
            open: &close,
            high: &high,
            low: &low,
            close: &close,
            volume: &volume,
        };
        let mut state = IncrementalState::stochastic(period, 3);
        state.rebuild_from(input, 0);
        state.rebuild_from(input, gap);
        assert!(state.last_work_rows() <= n - gap + CHECKPOINT_INTERVAL);
        let without_gap = |values: &[f64]| {
            values[..gap]
                .iter()
                .chain(&values[gap + 1..])
                .copied()
                .collect::<Vec<_>>()
        };
        let oracle = stochastic(
            &without_gap(&high),
            &without_gap(&low),
            &without_gap(&close),
            period,
            3,
        );
        for row in gap + period + 2..n {
            let k = state.output(0)[row - state.output_from(0)];
            let d = state.output(1)[row - state.output_from(1)];
            assert_eq!(
                (k, d),
                (oracle[row - 1].k.unwrap(), oracle[row - 1].d.unwrap())
            );
        }
    }

    #[test]
    fn seeded_parameterized_gap_oracle_covers_window_and_continue_kinds() {
        // A compact (gap rows deleted) run is independent of whitespace handling.
        // Fixed seeds and small bounded series keep the complete catalog inexpensive.
        let kinds = all_test_states();
        assert_eq!(kinds.len(), 26, "update the oracle when a kind is added");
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
                let second = 2 + next() as usize % 6;
                let third = 2 + next() as usize % 5;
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
                    let (full, mut state) =
                        parameterized_gap_case(*kind, period, second, third, input);
                    let (deleted, _) =
                        parameterized_gap_case(*kind, period, second, third, compact);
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
                        let width = gap_window_width(*kind, output, period, second, third);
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
                                    "{kind:?} {path} seed {seed:#x} params ({period},{second},{third}) shape {shape} output {output} row {row}: {found:?} != {want:?}, width {width:?}"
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

    fn gap_window_width(
        kind: TestKind,
        output: usize,
        period: usize,
        second: usize,
        _third: usize,
    ) -> Option<usize> {
        Some(match kind {
            TestKind::Ichimoku => [9, 26, 26, 52, 1][output],
            TestKind::Volume => {
                if output == 0 {
                    1
                } else {
                    period
                }
            }
            TestKind::RelativeVolume => period + 1,
            TestKind::Stochastic if output == 1 => period + second - 1,
            TestKind::SqueezeMomentum => squeeze_window_width(period, second),
            TestKind::PivotPoints => return None,
            TestKind::Sma
            | TestKind::Vwma
            | TestKind::Cci
            | TestKind::Donchian
            | TestKind::Bollinger
            | TestKind::Stochastic
            | TestKind::Cmf
            | TestKind::Mfi => period,
            _ => return None, // Recursive/cumulative kinds use every compact row.
        })
    }

    fn parameterized_gap_case(
        kind: TestKind,
        period: usize,
        second: usize,
        third: usize,
        input: IndicatorInput<'_>,
    ) -> (Vec<Vec<Option<f64>>>, IncrementalState) {
        let c = input.close;
        let h = input.high;
        let l = input.low;
        let v = input.volume;
        let p = period;
        let q = second;
        let s = third;
        macro_rules! single {
            ($dense:expr, $incremental:expr) => {
                (vec![$dense], $incremental)
            };
        }
        match kind {
            TestKind::Sma => single!(sma(c, p), IncrementalState::sma(p)),
            TestKind::Vwma => single!(vwma(c, v, p), IncrementalState::vwma(p)),
            TestKind::Ema => single!(ema(c, p), IncrementalState::ema(p)),
            TestKind::Cci => single!(cci(h, l, c, p), IncrementalState::cci(p)),
            TestKind::Rsi => single!(rsi(c, p), IncrementalState::rsi(p)),
            TestKind::StochasticRsi => single!(
                stochastic_rsi(c, p, q),
                IncrementalState::stochastic_rsi(p, q)
            ),
            TestKind::Atr => single!(atr(h, l, c, p), IncrementalState::atr(p)),
            TestKind::AdxDmi => {
                let points = adx_dmi(h, l, c, p);
                (
                    vec![
                        points.iter().map(|point| point.plus_di).collect(),
                        points.iter().map(|point| point.minus_di).collect(),
                        points.iter().map(|point| point.adx).collect(),
                    ],
                    IncrementalState::adx_dmi(p),
                )
            }
            TestKind::SuperTrend => single!(
                supertrend(h, l, c, p, 3.0),
                IncrementalState::supertrend(p, 3.0)
            ),
            TestKind::Keltner => {
                let points = keltner(h, l, c, p, 2.0);
                (
                    vec![
                        points.iter().map(|point| point.upper).collect(),
                        points.iter().map(|point| point.middle).collect(),
                        points.iter().map(|point| point.lower).collect(),
                    ],
                    IncrementalState::keltner(p, 2.0),
                )
            }
            TestKind::Donchian => {
                let points = donchian(h, l, p);
                (
                    vec![
                        points.iter().map(|point| point.upper).collect(),
                        points.iter().map(|point| point.middle).collect(),
                        points.iter().map(|point| point.lower).collect(),
                    ],
                    IncrementalState::donchian(p),
                )
            }
            TestKind::Bollinger => {
                let points = bollinger(c, p, 2.0);
                (
                    vec![
                        points.iter().map(|point| point.upper).collect(),
                        points.iter().map(|point| point.middle).collect(),
                        points.iter().map(|point| point.lower).collect(),
                    ],
                    IncrementalState::bollinger(p, 2.0),
                )
            }
            TestKind::Macd => {
                let points = macd(c, q, p + q, s);
                (
                    vec![
                        points.iter().map(|point| point.macd).collect(),
                        points.iter().map(|point| point.signal).collect(),
                        points.iter().map(|point| point.histogram).collect(),
                    ],
                    IncrementalState::macd(q, p + q, s),
                )
            }
            TestKind::Stochastic => {
                let points = stochastic(h, l, c, p, q);
                (
                    vec![
                        points.iter().map(|point| point.k).collect(),
                        points.iter().map(|point| point.d).collect(),
                    ],
                    IncrementalState::stochastic(p, q),
                )
            }
            TestKind::RelativeVolume => {
                let masked = v
                    .iter()
                    .zip(c)
                    .map(|(&volume, &close)| if close.is_finite() { volume } else { f64::NAN })
                    .collect::<Vec<_>>();
                single!(
                    relative_volume(&masked, p),
                    IncrementalState::relative_volume(p)
                )
            }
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
            TestKind::Cmf => single!(cmf(h, l, c, v, p), IncrementalState::cmf(p)),
            TestKind::Mfi => single!(mfi(h, l, c, v, p), IncrementalState::mfi(p)),
            TestKind::SqueezeMomentum => {
                let points = squeeze_momentum(h, l, c, p, 2.0, q, 1.5);
                (
                    vec![
                        points.iter().map(|point| point.momentum).collect(),
                        points
                            .iter()
                            .map(|point| point.squeeze_on.map(|_| 0.0))
                            .collect(),
                    ],
                    IncrementalState::squeeze_momentum(p, 2.0, q, 1.5),
                )
            }
            _ => {
                let state = all_test_states()
                    .into_iter()
                    .find(|(candidate, _)| *candidate == kind)
                    .unwrap()
                    .1;
                (expected(kind, input), state)
            }
        }
    }

    #[test]
    fn previously_unlisted_kinds_follow_declared_gap_rules() {
        // Ichimoku: 9/26/52-row extrema windows and instantaneous lagging close.
        // Pivot Points: session state continues over missing rows, never seeds
        // from a missing row; current gap output is blank.
        // Relative Volume: current volume plus the previous 5-row window.
        // Volume: instantaneous volume, and a 5-row volume-average window.
        #[derive(Clone, Copy)]
        enum GapRule {
            Window { width: usize },
            Session,
        }
        let kinds = [
            (TestKind::Ichimoku, GapRule::Window { width: 52 }),
            (TestKind::PivotPoints, GapRule::Session),
            (TestKind::RelativeVolume, GapRule::Window { width: 6 }),
            (TestKind::Volume, GapRule::Window { width: 5 }),
        ];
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
        for (kind, rule) in kinds {
            let actual = expected(kind, input);
            let deleted = expected(kind, compact);
            for (output, values) in actual.iter().enumerate() {
                for (row, &value) in values.iter().enumerate().take(77).skip(75) {
                    assert!(
                        !value.is_some_and(f64::is_finite),
                        "{kind:?} output {output} at gap {row}"
                    );
                }
                let first = match rule {
                    GapRule::Session => 77,
                    GapRule::Window { width } => 76 + width,
                };
                for row in first..n {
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
    fn ohlc_batch_matches_incremental_with_inverted_and_partial_whitespace_bars() {
        let mut states = all_test_states();
        let n = 120;
        let times = (0..n as i64).map(|row| row * 3_600).collect::<Vec<_>>();
        let mut close = (0..n)
            .map(|row| 100.0 + row as f64 * 0.3)
            .collect::<Vec<_>>();
        let mut high = close.iter().map(|v| v + 1.4).collect::<Vec<_>>();
        let mut low = close.iter().map(|v| v - 1.2).collect::<Vec<_>>();
        let volume = vec![10.0; n];
        high[8] = low[8] - 0.5;
        high[31] = f64::NAN;
        low[37] = f64::NAN;
        close[43] = f64::NAN;
        let kinds = [
            TestKind::Atr,
            TestKind::Keltner,
            TestKind::AdxDmi,
            TestKind::SuperTrend,
            TestKind::ParabolicSar,
            TestKind::Cci,
            TestKind::Stochastic,
            TestKind::Donchian,
            TestKind::Vwap,
            TestKind::VwapBands,
            TestKind::Mfi,
            TestKind::Cmf,
            TestKind::PivotPoints,
            TestKind::Ichimoku,
        ];
        states.retain(|(kind, _)| {
            kinds
                .iter()
                .any(|candidate| std::mem::discriminant(candidate) == std::mem::discriminant(kind))
        });
        let input = IndicatorInput {
            times: &times,
            open: &close,
            high: &high,
            low: &low,
            close: &close,
            volume: &volume,
        };
        assert_incremental_matches_full(&mut states, input, 0);
        for kind in [
            TestKind::Atr,
            TestKind::Keltner,
            TestKind::AdxDmi,
            TestKind::SuperTrend,
            TestKind::ParabolicSar,
        ] {
            assert!(
                expected(kind, input)[0][8].is_some_and(f64::is_finite),
                "{kind:?} must process the finite inverted range"
            );
        }
    }

    #[test]
    fn ohlc_windows_match_deleted_required_fields_after_recovery() {
        let kinds = [
            TestKind::Cci,
            TestKind::Stochastic,
            TestKind::Donchian,
            TestKind::Cmf,
            TestKind::Mfi,
            TestKind::PivotPoints,
            TestKind::Ichimoku,
        ];
        let n = 160;
        let times = (0..n as i64).map(|row| row * 3_600).collect::<Vec<_>>();
        let mut close = (0..n)
            .map(|row| 100.0 + (row as f64 * 0.43).sin() * 3.0 + row as f64 * 0.05)
            .collect::<Vec<_>>();
        let mut high = close.iter().map(|v| v + 1.4).collect::<Vec<_>>();
        let mut low = close.iter().map(|v| v - 1.2).collect::<Vec<_>>();
        let volume = (0..n).map(|row| (row % 13 + 1) as f64).collect::<Vec<_>>();
        high[8] = low[8] - 0.5;
        high[31] = f64::NAN;
        low[37] = f64::NAN;
        close[43] = f64::NAN;
        let input = IndicatorInput {
            times: &times,
            open: &close,
            high: &high,
            low: &low,
            close: &close,
            volume: &volume,
        };
        for kind in kinds {
            let needs_close = !matches!(kind, TestKind::Donchian);
            let kept = (0..n)
                .filter(|&row| {
                    high[row].is_finite()
                        && low[row].is_finite()
                        && (!needs_close || close[row].is_finite())
                })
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
            let actual = expected(kind, input);
            let deleted = expected(kind, compact);
            for (output, values) in actual.iter().enumerate() {
                for (row, &value) in values.iter().enumerate().skip(100) {
                    let compact_row = kept.binary_search(&row).expect("recovered row");
                    let observed = value.filter(|v| v.is_finite());
                    let want = deleted[output][compact_row].filter(|v| v.is_finite());
                    match (observed, want) {
                        (None, None) => {}
                        (Some(a), Some(b)) if (a - b).abs() <= 1e-9 * b.abs().max(1.0) => {}
                        _ => panic!("{kind:?} output {output} row {row}: {observed:?} != {want:?}"),
                    }
                }
            }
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

    fn all_test_states() -> Vec<(TestKind, IncrementalState)> {
        vec![
            (TestKind::Sma, IncrementalState::sma(5)),
            (TestKind::Ema, IncrementalState::ema(5)),
            (TestKind::Vwma, IncrementalState::vwma(5)),
            (TestKind::Cci, IncrementalState::cci(5)),
            (
                TestKind::StochasticRsi,
                IncrementalState::stochastic_rsi(5, 5),
            ),
            (TestKind::Donchian, IncrementalState::donchian(5)),
            (
                TestKind::PivotPoints,
                IncrementalState::pivot_points(PivotKind::Standard),
            ),
            (TestKind::Keltner, IncrementalState::keltner(5, 2.0)),
            (TestKind::AdxDmi, IncrementalState::adx_dmi(5)),
            (TestKind::ParabolicSar, IncrementalState::parabolic_sar()),
            (TestKind::SuperTrend, IncrementalState::supertrend(5, 3.0)),
            (TestKind::Ichimoku, IncrementalState::ichimoku()),
            (TestKind::Bollinger, IncrementalState::bollinger(5, 2.0)),
            (TestKind::Rsi, IncrementalState::rsi(5)),
            (TestKind::Macd, IncrementalState::macd(3, 6, 4)),
            (TestKind::Stochastic, IncrementalState::stochastic(5, 3)),
            (TestKind::Atr, IncrementalState::atr(5)),
            (TestKind::Vwap, IncrementalState::vwap()),
            (
                TestKind::VwapBands,
                IncrementalState::vwap_bands(VwapReset::Monthly, 1.0, 5.0),
            ),
            (TestKind::Twap, IncrementalState::twap(VwapReset::Session)),
            (
                TestKind::SqueezeMomentum,
                IncrementalState::squeeze_momentum(5, 2.0, 5, 1.5),
            ),
            (TestKind::Obv, IncrementalState::obv()),
            (
                TestKind::RelativeVolume,
                IncrementalState::relative_volume(5),
            ),
            (TestKind::Cmf, IncrementalState::cmf(5)),
            (TestKind::Mfi, IncrementalState::mfi(5)),
            (TestKind::Volume, IncrementalState::volume(5, false)),
        ]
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
        assert_final(
            "Relative Volume",
            IncrementalState::relative_volume(5),
            0,
            2.0,
        );

        assert_final("SMA", IncrementalState::sma(5), 0, 101.40892465759661);
        assert_final("EMA", IncrementalState::ema(5), 0, 101.96328975462541);
        assert_final("RSI", IncrementalState::rsi(5), 0, 46.373060486779785);
        assert_final("ATR", IncrementalState::atr(5), 0, 3.2412809844431);
        assert_final("VWAP", IncrementalState::vwap(), 0, 102.29616583077465);
        assert_final(
            "Bollinger upper",
            IncrementalState::bollinger(5, 2.0),
            0,
            104.49333048652335,
        );
        assert_final(
            "Bollinger middle",
            IncrementalState::bollinger(5, 2.0),
            1,
            101.40892465759663,
        );
        assert_final(
            "Bollinger lower",
            IncrementalState::bollinger(5, 2.0),
            2,
            98.32451882866991,
        );
        assert_final(
            "MACD",
            IncrementalState::macd(3, 6, 4),
            0,
            -0.7050224639613702,
        );
        assert_final(
            "MACD signal",
            IncrementalState::macd(3, 6, 4),
            1,
            -0.8431021200221607,
        );
        assert_final(
            "MACD histogram",
            IncrementalState::macd(3, 6, 4),
            2,
            0.13807965606079042,
        );
        assert_final(
            "Stochastic K",
            IncrementalState::stochastic(5, 3),
            0,
            53.516458777874405,
        );
        assert_final(
            "Stochastic D",
            IncrementalState::stochastic(5, 3),
            1,
            26.065449201630944,
        );
        assert_final("VWMA", IncrementalState::vwma(5), 0, 101.17891567509746);
        assert_final("CCI", IncrementalState::cci(5), 0, 39.56099529637163);
        assert_final(
            "Stochastic RSI",
            IncrementalState::stochastic_rsi(5, 5),
            0,
            100.0,
        );
        assert_final(
            "Donchian upper",
            IncrementalState::donchian(5),
            0,
            105.33825479950816,
        );
        assert_final(
            "Donchian middle",
            IncrementalState::donchian(5),
            1,
            101.958468227613,
        );
        assert_final(
            "Donchian lower",
            IncrementalState::donchian(5),
            2,
            98.57868165571782,
        );
        assert_final(
            "Keltner upper",
            IncrementalState::keltner(5, 2.0),
            0,
            108.44585172351161,
        );
        assert_final(
            "Keltner middle",
            IncrementalState::keltner(5, 2.0),
            1,
            101.96328975462541,
        );
        assert_final(
            "Keltner lower",
            IncrementalState::keltner(5, 2.0),
            2,
            95.4807277857392,
        );
        assert_final(
            "ADX +DI",
            IncrementalState::adx_dmi(5),
            0,
            25.528012909972404,
        );
        assert_final(
            "ADX -DI",
            IncrementalState::adx_dmi(5),
            1,
            29.52121748802997,
        );
        assert_final("ADX", IncrementalState::adx_dmi(5), 2, 31.00060976884448);
        assert_final(
            "Parabolic SAR",
            IncrementalState::parabolic_sar(),
            0,
            109.96264834890401,
        );
        assert_final(
            "SuperTrend",
            IncrementalState::supertrend(5, 3.0),
            0,
            98.98519436972305,
        );
        assert_final(
            "Ichimoku conversion",
            IncrementalState::ichimoku(),
            0,
            104.50536152514003,
        );
        assert_final(
            "Ichimoku base",
            IncrementalState::ichimoku(),
            1,
            103.72494716464809,
        );
        assert_final(
            "Ichimoku leading A",
            IncrementalState::ichimoku(),
            2,
            104.11515434489405,
        );
        assert_final(
            "Ichimoku leading B",
            IncrementalState::ichimoku(),
            3,
            102.6189862582996,
        );
        assert_final(
            "Ichimoku lagging",
            IncrementalState::ichimoku(),
            4,
            102.19616583077465,
        );
        assert_final("OBV", IncrementalState::obv(), 0, -220.0);
        assert_final("CMF", IncrementalState::cmf(5), 0, -0.12000000000000455);
        assert_final("MFI", IncrementalState::mfi(5), 0, 55.02457178668054);
        assert_final("Volume", IncrementalState::volume(5, false), 0, 60.0);
        assert_final("Volume MA", IncrementalState::volume(5, false), 1, 40.0);
        assert_final(
            "VWAP bands basis",
            IncrementalState::vwap_bands(VwapReset::Monthly, 1.0, 5.0),
            0,
            102.29616583077465,
        );
        assert_final(
            "VWAP bands standard upper",
            IncrementalState::vwap_bands(VwapReset::Monthly, 1.0, 5.0),
            1,
            102.29616583077465,
        );
        assert_final(
            "VWAP bands standard lower",
            IncrementalState::vwap_bands(VwapReset::Monthly, 1.0, 5.0),
            2,
            102.29616583077465,
        );
        assert_final(
            "VWAP bands percent upper",
            IncrementalState::vwap_bands(VwapReset::Monthly, 1.0, 5.0),
            3,
            107.41097412231339,
        );
        assert_final(
            "VWAP bands percent lower",
            IncrementalState::vwap_bands(VwapReset::Monthly, 1.0, 5.0),
            4,
            97.18135753923592,
        );

        for (kind, expected) in [
            (
                PivotKind::Standard,
                [
                    100.157759644733,
                    101.357759644733,
                    98.857759644733,
                    102.657759644733,
                    97.657759644733,
                ],
            ),
            (
                PivotKind::Fibonacci,
                [
                    100.157759644733,
                    101.112759644733,
                    99.202759644733,
                    101.702759644733,
                    98.612759644733,
                ],
            ),
            (
                PivotKind::Camarilla,
                [
                    100.05775964473301,
                    100.28692631139968,
                    99.82859297806634,
                    100.51609297806634,
                    99.59942631139968,
                ],
            ),
            (
                PivotKind::Woodie,
                [
                    100.13275964473301,
                    101.30775964473301,
                    98.80775964473301,
                    102.63275964473301,
                    97.63275964473301,
                ],
            ),
            (
                PivotKind::DeMark,
                [
                    99.85775964473302,
                    100.75775964473303,
                    98.25775964473303,
                    102.35775964473302,
                    97.35775964473302,
                ],
            ),
        ] {
            let mut state = IncrementalState::pivot_points(kind);
            state.rebuild_from(input, 0);
            for (output, expected) in expected.into_iter().enumerate() {
                let actual = *state
                    .output(output)
                    .last()
                    .expect("pivot reference output row");
                assert!(
                    (actual - expected).abs() < 1e-9,
                    "pivot {kind:?} output {output}: {actual} != {expected}"
                );
            }
        }
    }

    #[test]
    fn million_row_rsi_runtime_is_sparse_and_tail_updates_are_constant_work() {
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
        let mut state = IncrementalState::rsi(14);

        state.rebuild_from(input, 0);
        let canonical_output = state.take_output(0);
        assert_eq!(canonical_output.len(), rows - 14);
        state.release_transfer_capacity();
        // Each 1,024-row checkpoint now also stores the previous valid close and the valid
        // change count. This is necessary to repair across arbitrarily long gaps without a
        // backwards history scan; retained bytes still scale with checkpoints, not rows.
        assert!(state.runtime_bytes() < 64 * 1024);
        assert!(
            state.runtime_bytes()
                <= 2 * rows.div_ceil(CHECKPOINT_INTERVAL)
                    * std::mem::size_of::<Checkpoint<IndexedRsiState>>()
        );
        assert_eq!(state.transfer_capacity_bytes(), 0);

        state.rebuild_from(input, rows - 1);
        assert_eq!(state.last_work_rows(), 1);
        state.release_transfer_capacity();

        state.rebuild_from(input, rows / 2);
        assert!(state.last_work_rows() >= rows / 2);
        assert!(state.last_work_rows() < rows / 2 + CHECKPOINT_INTERVAL);
    }
}
