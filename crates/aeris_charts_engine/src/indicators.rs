//! Engine-owned indicator producers.
//!
//! Indicators are bound to a source series and recomputed on source updates; their outputs are
//! ordinary engine series (`aeris_charts_indicators` holds the pure math). Extracted from `lib.rs`.

use super::*;
use crate::custom_studies::{CustomBinding, CustomBindingState};
use std::borrow::Cow;

/// Scalar source selected by a study.  The aggregate sources are calculated from the source
/// bar's OHLC columns without changing the canonical source series or duplicating its storage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndicatorInputSource {
    Open,
    High,
    Low,
    #[default]
    Close,
    Hl2,
    Hlc3,
    Ohlc4,
    Hlcc4,
}

impl IndicatorInputSource {
    pub const ALL: [Self; 8] = [
        Self::Open,
        Self::High,
        Self::Low,
        Self::Close,
        Self::Hl2,
        Self::Hlc3,
        Self::Ohlc4,
        Self::Hlcc4,
    ];
}

/// Typed parameter kinds exposed to hosts when building study editors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndicatorParameterType {
    Integer,
    Number,
    Boolean,
    Source,
    Series,
    Choice,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct IndicatorParameterDescriptor {
    pub name: String,
    pub parameter_type: IndicatorParameterType,
    pub default: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
}

impl IndicatorParameterDescriptor {
    /// A choice has an ordered, nonempty option list and a default from that list.
    pub fn choice(name: &str, default: &str, options: &[&str]) -> Option<Self> {
        if options.is_empty() || !options.contains(&default) {
            return None;
        }
        Some(Self {
            name: name.into(),
            parameter_type: IndicatorParameterType::Choice,
            default: serde_json::json!(default),
            min: None,
            max: None,
            options: Some(options.iter().map(|option| (*option).into()).collect()),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IndicatorOutputDescriptor {
    pub name: String,
    pub index: usize,
    pub supports_style: bool,
}

/// Persistable presentation state for one output of an indicator binding.
///
/// The series store remains the owner of the live style. This compact snapshot is exposed with
/// the binding contract so a host can persist and restore a study without reconstructing styles
/// from indicator kind heuristics.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct IndicatorOutputStyle {
    pub visible: bool,
    pub line_color: Option<String>,
    pub line_width: Option<f64>,
    pub line_style: u8,
    pub point_markers: bool,
    pub up_color: Option<String>,
    pub down_color: Option<String>,
    pub area_top_color: Option<String>,
    pub area_bottom_color: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct IndicatorSchema {
    pub revision: u32,
    pub kind: String,
    pub parameters: Vec<IndicatorParameterDescriptor>,
    pub outputs: Vec<IndicatorOutputDescriptor>,
}

pub const INDICATOR_SCHEMA_REVISION: u32 = 2;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IndicatorKind {
    Sma {
        period: usize,
    },
    Ema {
        period: usize,
    },
    Volume {
        period: usize,
        /// Smooths the volume average exponentially instead of over a simple window. Earlier
        /// saved definitions carry no flag and keep the simple average.
        #[serde(default)]
        exponential: bool,
    },
    Custom {
        type_id: String,
        version: u32,
        parameters: BTreeMap<String, serde_json::Value>,
        output_count: usize,
    },
}

impl IndicatorKind {
    /// Resolve the browser's legacy name/period schema query to an engine definition. The
    /// deviation argument is accepted for compatibility; no remaining built-in study uses it.
    pub fn schema_definition(kind: &str, period: usize, _deviation: f64) -> Option<Self> {
        Some(match kind {
            "sma" => Self::Sma { period },
            "ema" => Self::Ema { period },
            "volume" => Self::Volume {
                period,
                exponential: true,
            },
            _ => return None,
        })
    }
}

/// One live indicator producer's typed, runtime-independent definition.
///
/// Bindings are enumerated in creation order, which is also dependency order: an output must
/// exist before it can become a later binding's source. Hosts can therefore recreate bindings in
/// this order while remapping each old output identity to the newly returned output identity.
#[derive(Clone, Debug, PartialEq)]
pub struct IndicatorBindingInfo {
    /// Stable chart-local binding identity, equal to the first output identity.
    pub binding_id: SeriesId,
    pub kind: IndicatorKind,
    pub source: SeriesId,
    pub source_input: IndicatorInputSource,
    /// Parallel volume column source for the Volume study; `None` means no volume column.
    pub volume_source: Option<SeriesId>,
    /// Higher-timeframe bucket interval in seconds when bound as a non-repainting MTF indicator.
    pub mtf_interval_seconds: Option<u32>,
    /// Output identities in the indicator's documented order.
    pub outputs: Vec<SeriesId>,
    /// Per-output presentation snapshots in the same order as `outputs`.
    pub styles: Vec<IndicatorOutputStyle>,
}

pub(crate) struct IndicatorBinding {
    pub(crate) source: SeriesId,
    pub(crate) source_input: IndicatorInputSource,
    pub(crate) kind: IndicatorKind,
    pub(crate) outputs: Vec<SeriesId>,
    /// Parallel volume column source (Volume); `None` = no volume column.
    pub(crate) volume_source: Option<SeriesId>,
    /// Optional higher-timeframe resampling interval in seconds (non-repainting stepped projection).
    pub(crate) mtf_interval_seconds: Option<u32>,
    pub(crate) runtime: BindingRuntime,
    pub(crate) source_generation: u64,
    pub(crate) volume_generation: Option<u64>,
    pub(crate) inputs: BindingInputs,
}

/// A binding's derived price input (HL2 and the other averages) and its volume aligned to the
/// source timestamps. Both persist between updates and are rewritten from the first changed source
/// row, so a live tick never rebuilds a full-length column.
#[derive(Default)]
pub(crate) struct BindingInputs {
    derived: Vec<f64>,
    volume: Vec<f64>,
    /// First source row with a finite selected input, when one exists.
    leading: Option<usize>,
    last_rows: usize,
}

impl BindingInputs {
    /// Rewrite rows from source row `from` on. Source and volume rows before `from` must be
    /// unchanged since the previous refresh. Source rows without a volume sample at their
    /// timestamp take `missing_volume`.
    pub(crate) fn refresh(
        &mut self,
        from: usize,
        source_input: IndicatorInputSource,
        times: &[i64],
        values: [&[f64]; 4],
        volume: Option<(&[i64], &[f64])>,
        missing_volume: f64,
    ) {
        let n = times.len();
        let from = from.min(n);
        self.last_rows = 0;
        if let Some(price) = derived_price(source_input) {
            self.derived.truncate(from);
            let start = self.derived.len();
            self.last_rows += n - start;
            self.derived.extend((start..n).map(|row| {
                price([
                    values[0][row],
                    values[1][row],
                    values[2][row],
                    values[3][row],
                ])
            }));
        } else if self.derived.capacity() > 0 {
            self.derived = Vec::new();
        }
        if let Some((volume_times, volume_values)) = volume {
            self.volume.truncate(from);
            let start = self.volume.len();
            self.last_rows += n - start;
            let mut volume_row = times.get(start).map_or(volume_times.len(), |&time| {
                volume_times.partition_point(|&volume_time| volume_time < time)
            });
            for &time in &times[start..] {
                while volume_times.get(volume_row).is_some_and(|&t| t < time) {
                    volume_row += 1;
                }
                let value = if volume_times.get(volume_row) == Some(&time) {
                    volume_values.get(volume_row).copied()
                } else {
                    None
                };
                self.volume.push(value.unwrap_or(missing_volume));
            }
        } else if self.volume.capacity() > 0 {
            self.volume = Vec::new();
        }
        if !self.leading.is_some_and(|leading| leading < from) {
            let close = self.close(source_input, values);
            self.leading = close.iter().position(|value| value.is_finite());
        }
    }

    pub(crate) fn close<'a>(
        &'a self,
        source_input: IndicatorInputSource,
        values: [&'a [f64]; 4],
    ) -> &'a [f64] {
        match source_input {
            IndicatorInputSource::Open => values[0],
            IndicatorInputSource::High => values[1],
            IndicatorInputSource::Low => values[2],
            IndicatorInputSource::Close => values[3],
            IndicatorInputSource::Hl2
            | IndicatorInputSource::Hlc3
            | IndicatorInputSource::Ohlc4
            | IndicatorInputSource::Hlcc4 => &self.derived,
        }
    }

    /// Volume per source row, or empty when the binding has no volume source.
    pub(crate) fn volume(&self) -> &[f64] {
        &self.volume
    }

    /// First source row with a finite selected input, or `None` when every row is a gap.
    pub(crate) fn leading(&self) -> Option<usize> {
        self.leading
    }

    /// Rows rewritten by the last refresh.
    pub(crate) fn last_rows(&self) -> usize {
        self.last_rows
    }

    pub(crate) fn capacity_bytes(&self) -> usize {
        (self.derived.capacity() + self.volume.capacity()) * std::mem::size_of::<f64>()
    }
}

fn derived_price(source: IndicatorInputSource) -> Option<fn([f64; 4]) -> f64> {
    match source {
        IndicatorInputSource::Open
        | IndicatorInputSource::High
        | IndicatorInputSource::Low
        | IndicatorInputSource::Close => None,
        IndicatorInputSource::Hl2 => Some(|[_, high, low, _]| (high + low) * 0.5),
        IndicatorInputSource::Hlc3 => Some(|[_, high, low, close]| (high + low + close) / 3.0),
        IndicatorInputSource::Ohlc4 => {
            Some(|[open, high, low, close]| (open + high + low + close) * 0.25)
        }
        IndicatorInputSource::Hlcc4 => {
            Some(|[_, high, low, close]| (high + low + 2.0 * close) * 0.25)
        }
    }
}

pub(crate) enum BindingRuntime {
    BuiltIn(Box<aeris_charts_indicators::IncrementalState>),
    Custom(CustomBinding),
}

impl BindingRuntime {
    pub(crate) fn custom(&self) -> Option<&CustomBinding> {
        match self {
            Self::Custom(custom) => Some(custom),
            Self::BuiltIn(_) => None,
        }
    }

    pub(crate) fn custom_mut(&mut self) -> Option<&mut CustomBinding> {
        match self {
            Self::Custom(custom) => Some(custom),
            Self::BuiltIn(_) => None,
        }
    }

    fn built_in(&mut self) -> &mut aeris_charts_indicators::IncrementalState {
        match self {
            Self::BuiltIn(runtime) => runtime.as_mut(),
            Self::Custom(_) => unreachable!("custom bindings are dispatched before built-in work"),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct IndicatorChange {
    pub(crate) from: usize,
    pub(crate) previous_generation: u64,
    pub(crate) full_replace: bool,
}

/// Chart-wide chrome policy for engine-owned indicator bindings.
///
/// The engine retains this policy so newly-created and restored bindings cannot silently diverge
/// from existing outputs. Hosts choose the preference; they do not walk output series to enforce
/// it themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IndicatorChromeOptions {
    pub name_labels_visible: bool,
    pub value_labels_visible: bool,
    pub price_lines_visible: bool,
}

/// Where an indicator binding draws relative to the series it is computed from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndicatorPane {
    /// Over the source's pane on its overlay scale, without a price axis of its own. Volume
    /// keeps to the bottom fifth of the pane so it never covers the bars it was traded in.
    Source,
    /// In a pane of its own below the chart.
    Separate,
}

impl Default for IndicatorChromeOptions {
    fn default() -> Self {
        Self {
            name_labels_visible: true,
            value_labels_visible: true,
            // A last-value line per indicator plot crowds the price pane; hosts opt in.
            price_lines_visible: false,
        }
    }
}

/// Share of the source pane kept clear above volume drawn over it.
const VOLUME_OVERLAY_TOP_MARGIN: f64 = 0.8;
/// Top headroom on a dedicated volume pane; bottom stays at 0.0 so columns rest on the pane floor.
const VOLUME_SEPARATE_TOP_MARGIN: f64 = 0.2;

/// An indicator output series' lineage: which binding it belongs to (kind + params), the
/// source series it derives from, and which output slot it is (Bollinger: 0 = upper,
/// 1 = middle, 2 = lower; SMA/EMA: always 0). Platforms read this to render their own
/// indicator chrome (legend chips, counts, settings) without the engine owning any UI.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct IndicatorInfo {
    /// Stable identity shared by every output of this binding. The first output's opaque series
    /// identity is safe because output identities are monotonic and the binding owns all outputs.
    pub binding_id: SeriesId,
    pub kind: Cow<'static, str>,
    pub parameters: IndicatorParameters,
    pub period: usize,
    pub source: SeriesId,
    pub source_input: IndicatorInputSource,
    pub volume_source: Option<SeriesId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mtf_interval_seconds: Option<u32>,
    /// Current engine-owned presentation state for this output.
    pub style: IndicatorOutputStyle,
    pub output_name: Cow<'static, str>,
    /// The output's display label in the chart's [`ChartLanguage`] (see
    /// [`indicator_output_label`]), recomputed on every query.
    pub output_label: Cow<'static, str>,
    pub output_index: usize,
    pub output_count: usize,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct IndicatorParameters {
    pub period: Option<usize>,
    pub exponential: Option<bool>,
    pub custom: Option<BTreeMap<String, serde_json::Value>>,
}

fn indicator_default_line_width(kind: &IndicatorKind, output_index: usize) -> f64 {
    // The volume average is a thin guide, like EMA.
    if matches!(kind, IndicatorKind::Volume { .. }) && output_index == 1 {
        return 1.0;
    }
    if matches!(kind, IndicatorKind::Ema { .. }) {
        1.0
    } else {
        2.0
    }
}

/// Deterministic MA palette cycle (slot 0 keeps canonical `DEFAULT_LINE_COLOR` so single-MA
/// charts stay consistent; subsequent MAs step through distinct high-contrast hues).
const MA_PALETTE: [SeriesDefaultColor; 6] = [
    SeriesDefaultColor::Fixed(crate::DEFAULT_LINE_COLOR),
    SeriesDefaultColor::Themed {
        dark: Color::rgb(0xff, 0x98, 0x00),
        light: Color::rgb(0xe6, 0x51, 0x00),
    },
    SeriesDefaultColor::Themed {
        dark: Color::rgb(0xab, 0x47, 0xbc),
        light: Color::rgb(0x8e, 0x24, 0xaa),
    },
    SeriesDefaultColor::Themed {
        dark: Color::rgb(0x00, 0xbc, 0xd4),
        light: Color::rgb(0x00, 0x83, 0x8f),
    },
    SeriesDefaultColor::Themed {
        dark: Color::rgb(0xec, 0x40, 0x7a),
        light: Color::rgb(0xc2, 0x18, 0x5b),
    },
    SeriesDefaultColor::Themed {
        dark: Color::rgb(0x66, 0xbb, 0x6a),
        light: Color::rgb(0x2e, 0x7d, 0x32),
    },
];

fn is_moving_average_kind(kind: &IndicatorKind) -> bool {
    matches!(kind, IndicatorKind::Sma { .. } | IndicatorKind::Ema { .. })
}

fn indicator_default_color(
    kind: &IndicatorKind,
    output_index: usize,
    ma_cycle_index: usize,
) -> Option<SeriesDefaultColor> {
    match kind {
        IndicatorKind::Sma { .. } | IndicatorKind::Ema { .. } => {
            Some(MA_PALETTE[ma_cycle_index % MA_PALETTE.len()])
        }
        IndicatorKind::Volume { .. } => match output_index {
            1 => Some(SeriesDefaultColor::Fixed(crate::frame::ACCENT)),
            _ => None,
        },
        IndicatorKind::Custom { .. } => None,
    }
}

impl ChartEngine {
    pub(crate) fn reset_indicator_output_styles_to_defaults(&mut self) {
        let outputs = self
            .indicators
            .iter()
            .map(|binding| (binding.kind.clone(), binding.outputs.clone()))
            .collect::<Vec<_>>();
        for (kind, ids) in outputs {
            for (output_index, id) in ids.into_iter().enumerate() {
                let custom_style = match &kind {
                    IndicatorKind::Custom {
                        type_id, version, ..
                    } => self
                        .custom_studies
                        .get(type_id)
                        .filter(|registration| registration.definition.version == *version)
                        .and_then(|registration| registration.definition.outputs.get(output_index))
                        .map(|output| output.default_style.clone()),
                    _ => None,
                };
                let Some(series) = self.series_entry_mut(id) else {
                    continue;
                };
                series.countdown_visible = false;
                series.line_width = Some(indicator_default_line_width(&kind, output_index));
                series.line_style = 0;
                series.line_color = None;
                if let Some(style) = custom_style {
                    series.visible = style.visible;
                    series.line_width = style.line_width;
                    series.line_color = style.line_color;
                    series.line_style = style.line_style;
                    series.point_markers = style.point_markers;
                    series.up_color = style.up_color;
                    series.down_color = style.down_color;
                    series.area_top_color = style.area_top_color;
                    series.area_bottom_color = style.area_bottom_color;
                }
            }
        }
    }

    /// Applies Aeris's canonical four-state momentum palette to an existing histogram series.
    ///
    /// Colors are derived from each value's sign and whether it moved toward or away from zero.
    /// The caller owns only the semantic request; Aeris retains palette and row-style ownership.
    pub fn apply_momentum_histogram_colors(&mut self, id: SeriesId) -> bool {
        if self
            .series_entry(id)
            .is_none_or(|series| series.kind != SeriesKind::Histogram)
        {
            return false;
        }
        let market = self.market_colors();
        let Some(colors) = self
            .data
            .series_data(id)
            .map(|(_, values)| momentum_histogram_colors(values[3], market))
        else {
            return false;
        };
        self.set_series_point_colors(id, Some(colors), None, None)
    }

    /// Per-point palettes are stored on the data layer, so a market-color change recolors every
    /// external momentum histogram from its values.
    pub(crate) fn refresh_momentum_histogram_colors(&mut self) {
        for id in self.external_momentum_histogram_series() {
            self.apply_momentum_histogram_colors(id);
        }
    }

    pub(crate) fn indicator_memory_usage(&self) -> (usize, usize) {
        self.indicators.iter().fold((0, 0), |usage, binding| {
            (
                usage.0
                    + match &binding.runtime {
                        BindingRuntime::BuiltIn(runtime) => runtime.runtime_bytes(),
                        BindingRuntime::Custom(_) => 0,
                    }
                    + binding.inputs.capacity_bytes(),
                usage.1
                    + match &binding.runtime {
                        BindingRuntime::BuiltIn(runtime) => runtime.transfer_capacity_bytes(),
                        BindingRuntime::Custom(_) => 0,
                    },
            )
        })
    }

    /// Source rows read by each binding's last update, including derived-input and aligned-volume
    /// rows it rewrote, summed over bindings.
    pub fn last_indicator_work_rows(&self) -> usize {
        self.indicators
            .iter()
            .map(|binding| {
                binding.inputs.last_rows()
                    + match &binding.runtime {
                        BindingRuntime::BuiltIn(runtime) => runtime.last_work_rows(),
                        BindingRuntime::Custom(_) => 0,
                    }
            })
            .sum()
    }

    /// Return one typed definition for each live indicator binding in creation/dependency order.
    pub fn indicator_bindings(&self) -> Vec<IndicatorBindingInfo> {
        self.indicators
            .iter()
            .map(|binding| IndicatorBindingInfo {
                binding_id: binding.outputs[0],
                kind: binding.kind.clone(),
                source: binding.source,
                source_input: binding.source_input,
                volume_source: binding.volume_source,
                mtf_interval_seconds: binding.mtf_interval_seconds,
                outputs: binding.outputs.clone(),
                styles: binding
                    .outputs
                    .iter()
                    .filter_map(|&id| self.series_entry(id).map(indicator_output_style))
                    .collect(),
            })
            .collect()
    }

    /// Whether the chart currently owns at least one live native indicator binding.
    #[must_use]
    pub fn has_indicator_bindings(&self) -> bool {
        !self.indicators.is_empty()
    }

    /// Remove every native indicator binding as one engine-owned operation.
    pub fn clear_indicator_bindings(&mut self) -> bool {
        let binding_ids = self
            .indicators
            .iter()
            .filter_map(|binding| binding.outputs.first().copied())
            .collect::<Vec<_>>();
        if binding_ids.is_empty() {
            return false;
        }
        // One undo brings every binding back.
        self.begin_history_group();
        for binding_id in binding_ids {
            let _ = self.remove_indicator_binding(binding_id);
        }
        self.end_history_group();
        true
    }

    /// Current chart-wide chrome policy inherited by every engine-owned indicator output.
    #[must_use]
    pub const fn indicator_chrome_options(&self) -> IndicatorChromeOptions {
        self.indicator_chrome
    }

    /// Apply one chart-wide indicator chrome policy to current and future bindings.
    pub fn set_indicator_chrome_options(&mut self, options: IndicatorChromeOptions) -> bool {
        let mut changed = self.indicator_chrome != options;
        self.indicator_chrome = options;
        let outputs = self
            .indicators
            .iter()
            .flat_map(|binding| binding.outputs.iter().copied())
            .collect::<Vec<_>>();
        for output in outputs {
            if let Some(series) = self.series_entry_mut(output) {
                changed |= series.title_visible != options.name_labels_visible
                    || series.last_value_visible != options.value_labels_visible
                    || series.price_line_visible != options.price_lines_visible;
                series.title_visible = options.name_labels_visible;
                series.last_value_visible = options.value_labels_visible;
                series.price_line_visible = options.price_lines_visible;
            }
        }
        changed |= self.apply_indicator_chrome_to_external_studies(options);
        if changed {
            self.invalidate_frame_layout_and_axis();
        }
        changed
    }

    /// Set every output in one binding visible or hidden as one engine-owned operation.
    pub fn set_indicator_binding_visible(&mut self, binding_id: SeriesId, visible: bool) -> bool {
        let Some(outputs) = self
            .indicators
            .iter()
            .find(|binding| binding.outputs.first() == Some(&binding_id))
            .map(|binding| binding.outputs.clone())
        else {
            return false;
        };
        let changed = outputs.iter().any(|&output| {
            self.series_entry(output)
                .is_some_and(|series| series.visible != visible)
        });
        for output in outputs {
            self.set_series_visible(output, visible);
        }
        changed
    }

    /// Where one binding currently draws: over its source's pane or in a pane of its own.
    #[must_use]
    pub fn indicator_binding_pane(&self, binding_id: SeriesId) -> Option<IndicatorPane> {
        let binding = self
            .indicators
            .iter()
            .find(|binding| binding.outputs.first() == Some(&binding_id))?;
        let source_pane = self.series_entry(binding.source)?.pane_index;
        let output_pane = self.series_entry(binding_id)?.pane_index;
        Some(if output_pane == source_pane {
            IndicatorPane::Source
        } else {
            IndicatorPane::Separate
        })
    }

    /// Move every output of one binding over its source's pane or into a fresh pane of its own,
    /// as one engine-owned operation. A pane the outputs leave empty collapses. Returns whether
    /// the placement changed.
    pub fn set_indicator_binding_pane(
        &mut self,
        binding_id: SeriesId,
        pane: IndicatorPane,
    ) -> bool {
        let Some((source, outputs, volume)) = self
            .indicators
            .iter()
            .find(|binding| binding.outputs.first() == Some(&binding_id))
            .map(|binding| {
                (
                    binding.source,
                    binding.outputs.clone(),
                    matches!(binding.kind, IndicatorKind::Volume { .. }),
                )
            })
        else {
            return false;
        };
        if self.indicator_binding_pane(binding_id) == Some(pane) {
            return false;
        }
        match pane {
            IndicatorPane::Source => {
                for &output in &outputs {
                    // Collapsing the pane an output leaves renumbers the panes below it.
                    let Some(source_pane) = self.series_entry(source).map(|s| s.pane_index) else {
                        return false;
                    };
                    // The source pane exists, so no pane is created and no stretch applies.
                    if !self.try_set_series_pane(output, source_pane, None) {
                        return false;
                    }
                    self.set_series_price_scale(output, PriceScaleTarget::Overlay);
                }
                if volume && let Some(source_pane) = self.series_entry(source).map(|s| s.pane_index)
                {
                    self.set_price_scale_margins_for(
                        source_pane,
                        PriceScaleTarget::Overlay,
                        VOLUME_OVERLAY_TOP_MARGIN,
                        0.0,
                    );
                }
            }
            IndicatorPane::Separate => {
                self.place_outputs_in_oscillator_pane(&outputs);
                for &output in &outputs {
                    self.set_series_price_scale(output, PriceScaleTarget::Right);
                }
                if volume && let Some(pane) = self.series_entry(binding_id).map(|s| s.pane_index) {
                    self.set_price_scale_margins_for(
                        pane,
                        PriceScaleTarget::Right,
                        VOLUME_SEPARATE_TOP_MARGIN,
                        0.0,
                    );
                }
            }
        }
        self.invalidate_frame_layout_and_axis();
        self.indicator_binding_pane(binding_id) == Some(pane)
    }

    /// Remove one complete indicator binding by its stable binding identity.
    pub fn remove_indicator_binding(&mut self, binding_id: SeriesId) -> bool {
        if !self
            .indicators
            .iter()
            .any(|binding| binding.outputs.first() == Some(&binding_id))
        {
            return false;
        }
        self.remove_series(binding_id)
    }

    /// Remove the complete native indicator binding that owns one output series.
    pub fn remove_indicator_for_series(&mut self, series_id: SeriesId) -> bool {
        let Some(binding_id) = self.indicator_binding_id(series_id) else {
            return false;
        };
        self.remove_indicator_binding(binding_id)
    }

    /// Replace one output's presentation atomically while retaining the binding and output id.
    /// Invalid widths are rejected before any series state is changed.
    pub fn set_indicator_output_style(
        &mut self,
        output: SeriesId,
        style: IndicatorOutputStyle,
    ) -> bool {
        if !output_style_is_valid(&style)
            || !self
                .indicators
                .iter()
                .any(|binding| binding.outputs.contains(&output))
        {
            return false;
        }
        let visible = style.visible;
        self.write_output_style(output, style, visible)
    }

    /// Write a validated output style. `painted_visible` is the series' resulting visibility; it
    /// goes through `set_series_visible` so autoscale and axes stop following a hidden line.
    pub(crate) fn write_output_style(
        &mut self,
        output: SeriesId,
        style: IndicatorOutputStyle,
        painted_visible: bool,
    ) -> bool {
        let Some(series) = self.series_entry_mut(output) else {
            return false;
        };
        series.line_color = style.line_color;
        series.line_width = style.line_width;
        series.line_style = style.line_style;
        series.point_markers = style.point_markers;
        series.up_color = style.up_color;
        series.down_color = style.down_color;
        series.area_top_color = style.area_top_color;
        series.area_bottom_color = style.area_bottom_color;
        self.invalidate_frame_series(output);
        self.set_series_visible(output, painted_visible);
        true
    }

    /// The binding an output series belongs to, or `None` when `id` is not an indicator output
    /// (a plain series, an unknown/removed id, or a source series itself).
    pub fn indicator_info(&self, id: SeriesId) -> Option<IndicatorInfo> {
        self.indicators.iter().find_map(|binding| {
            binding
                .outputs
                .iter()
                .position(|&output| output == id)
                .map(|output_index| {
                    let (kind, period, parameters) = match binding.kind {
                        IndicatorKind::Custom { ref parameters, .. } => (
                            "custom",
                            0,
                            IndicatorParameters {
                                custom: Some(parameters.clone()),
                                ..Default::default()
                            },
                        ),
                        IndicatorKind::Sma { period } => (
                            "sma",
                            period,
                            IndicatorParameters {
                                period: Some(period),
                                ..IndicatorParameters::default()
                            },
                        ),
                        IndicatorKind::Ema { period } => (
                            "ema",
                            period,
                            IndicatorParameters {
                                period: Some(period),
                                ..IndicatorParameters::default()
                            },
                        ),
                        IndicatorKind::Volume {
                            period,
                            exponential,
                        } => (
                            "volume",
                            period,
                            IndicatorParameters {
                                period: Some(period),
                                exponential: Some(exponential),
                                ..IndicatorParameters::default()
                            },
                        ),
                    };
                    let output_name = if let IndicatorKind::Custom {
                        ref type_id,
                        ref version,
                        ..
                    } = binding.kind
                    {
                        Cow::Owned(
                            self.custom_studies
                                .get(type_id)
                                .filter(|d| d.definition.version == *version)
                                .and_then(|d| d.definition.outputs.get(output_index))
                                .map_or_else(
                                    || format!("Output {}", output_index + 1),
                                    |o| o.name.clone(),
                                ),
                        )
                    } else {
                        Cow::Borrowed(indicator_output_name(&binding.kind, output_index))
                    };
                    // A custom study's output names are the host's own words in every language.
                    let output_label = if matches!(binding.kind, IndicatorKind::Custom { .. }) {
                        output_name.clone()
                    } else {
                        Cow::Owned(indicator_output_label(
                            &binding.kind,
                            output_index,
                            self.language,
                        ))
                    };
                    IndicatorInfo {
                        binding_id: binding.outputs[0],
                        kind: if let IndicatorKind::Custom { ref type_id, .. } = binding.kind {
                            Cow::Owned(type_id.clone())
                        } else {
                            Cow::Borrowed(kind)
                        },
                        parameters,
                        period,
                        source: binding.source,
                        source_input: binding.source_input,
                        volume_source: binding.volume_source,
                        mtf_interval_seconds: binding.mtf_interval_seconds,
                        style: self
                            .series_entry(binding.outputs[output_index])
                            .map(indicator_output_style)
                            .unwrap_or_default(),
                        output_name,
                        output_label,
                        output_index,
                        output_count: binding.outputs.len(),
                    }
                })
        })
    }

    /// Add a Rust-native simple moving-average producer. The returned line series is owned by the
    /// engine and is recomputed whenever its source series changes.
    pub fn add_sma(&mut self, source: SeriesId, period: usize) -> Option<SeriesId> {
        self.add_indicator_kind(source, IndicatorKind::Sma { period }, None)
            .into_iter()
            .next()
    }

    /// Add a Rust-native exponential moving-average producer.
    pub fn add_ema(&mut self, source: SeriesId, period: usize) -> Option<SeriesId> {
        self.add_indicator_kind(source, IndicatorKind::Ema { period }, None)
            .into_iter()
            .next()
    }

    /// Add an engine-owned volume histogram and exponential moving-average line in its own pane.
    pub fn add_volume(
        &mut self,
        source: SeriesId,
        volume_source: SeriesId,
        period: usize,
    ) -> Vec<SeriesId> {
        self.add_indicator_kind(
            source,
            IndicatorKind::Volume {
                period,
                exponential: true,
            },
            Some(volume_source),
        )
    }

    /// Add an indicator from its typed definition, applying the same output, pane, and chrome
    /// defaults as the specialized convenience methods. Invalid definitions return no outputs and
    /// leave the chart unchanged.
    pub fn add_indicator_kind(
        &mut self,
        source: SeriesId,
        kind: IndicatorKind,
        volume_source: Option<SeriesId>,
    ) -> Vec<SeriesId> {
        self.add_indicator_kind_with_input(source, IndicatorInputSource::Close, kind, volume_source)
    }

    /// Add an indicator with an explicit scalar source. Existing convenience methods use close;
    /// this typed path is used for hlc3/hl2 and other study-input selections.
    pub fn add_indicator_kind_with_input(
        &mut self,
        source: SeriesId,
        source_input: IndicatorInputSource,
        kind: IndicatorKind,
        volume_source: Option<SeriesId>,
    ) -> Vec<SeriesId> {
        self.add_indicator_kind_internal(source, source_input, kind, volume_source, None)
    }

    /// Add a Multi-Timeframe (MTF) indicator computed on UTC-aligned `interval_seconds` resampled
    /// bars and projected onto the source timeline as a non-repainting stepped series (completed
    /// higher-timeframe bars only — strictly zero lookahead).
    pub fn add_mtf_indicator(
        &mut self,
        source: SeriesId,
        interval_seconds: u32,
        kind: IndicatorKind,
        volume_source: Option<SeriesId>,
    ) -> Vec<SeriesId> {
        self.add_mtf_indicator_with_input(
            source,
            IndicatorInputSource::Close,
            interval_seconds,
            kind,
            volume_source,
        )
    }

    /// Add a Multi-Timeframe (MTF) indicator with an explicit scalar source input.
    pub fn add_mtf_indicator_with_input(
        &mut self,
        source: SeriesId,
        source_input: IndicatorInputSource,
        interval_seconds: u32,
        kind: IndicatorKind,
        volume_source: Option<SeriesId>,
    ) -> Vec<SeriesId> {
        if interval_seconds == 0 || matches!(kind, IndicatorKind::Custom { .. }) {
            return Vec::new();
        }
        self.add_indicator_kind_internal(
            source,
            source_input,
            kind,
            volume_source,
            Some(interval_seconds),
        )
    }

    fn add_indicator_kind_internal(
        &mut self,
        source: SeriesId,
        source_input: IndicatorInputSource,
        kind: IndicatorKind,
        volume_source: Option<SeriesId>,
        mtf_interval_seconds: Option<u32>,
    ) -> Vec<SeriesId> {
        let ids = self.add_indicator(
            source,
            source_input,
            kind.clone(),
            volume_source,
            mtf_interval_seconds,
        );
        match kind {
            IndicatorKind::Volume { .. } => {
                if let Some(&histogram) = ids.first() {
                    self.convert_series_kind(histogram, SeriesKind::Histogram);
                    // Volume columns read in the direction of the bar that traded them.
                    if let Some(series) = self.series_entry_mut(histogram) {
                        series.histogram_updown = true;
                    }
                    self.place_outputs_in_oscillator_pane(&ids);
                    if let Some(pane) = self.series_entry(histogram).map(|s| s.pane_index) {
                        self.set_price_scale_margins_for(
                            pane,
                            PriceScaleTarget::Right,
                            VOLUME_SEPARATE_TOP_MARGIN,
                            0.0,
                        );
                    }
                }
            }
            IndicatorKind::Sma { .. } | IndicatorKind::Ema { .. } => {
                if let Some((pane, target)) = self.series_price_scale(source) {
                    for &id in &ids {
                        if let Some((output_pane, output_target)) = self.series_price_scale(id) {
                            if output_pane != pane {
                                self.set_series_pane(id, pane, None);
                            }
                            if output_target != target {
                                self.set_series_price_scale(id, target);
                            }
                        }
                    }
                }
            }
            IndicatorKind::Custom { .. } => {}
        }
        if let Some(&binding) = ids.first() {
            self.record_indicator_added(binding);
        }
        ids
    }

    /// Change the scalar source of an existing binding while retaining all output identities.
    /// The owner rebuilds from the source and propagates the revision to chained studies.
    pub fn set_indicator_input_source(
        &mut self,
        output: SeriesId,
        source_input: IndicatorInputSource,
    ) -> bool {
        let Some(index) = self
            .indicators
            .iter()
            .position(|binding| binding.outputs.contains(&output))
        else {
            return false;
        };
        if self.indicators[index].source_input == source_input {
            return true;
        }
        let kind = self.indicators[index].kind.clone();
        self.indicators[index].source_input = source_input;
        match &mut self.indicators[index].runtime {
            BindingRuntime::Custom(custom) => custom.state = CustomBindingState::Pending,
            runtime @ BindingRuntime::BuiltIn(_) => {
                *runtime = BindingRuntime::BuiltIn(Box::new(incremental_state(&kind)));
            }
        }
        self.indicator_changes.clear();
        let changes = self.rebuild_indicator(index, 0, true);
        self.indicator_changes.extend(changes.into_iter().flatten());
        self.propagate_indicator_changes();
        self.sync_time_points();
        true
    }

    /// Return the bounded typed editor schema for an indicator definition.
    pub fn indicator_schema(kind: &IndicatorKind) -> IndicatorSchema {
        if let IndicatorKind::Custom {
            type_id,
            parameters,
            output_count,
            ..
        } = kind
        {
            return IndicatorSchema {
                revision: INDICATOR_SCHEMA_REVISION,
                kind: type_id.clone(),
                parameters: parameters
                    .iter()
                    .map(|(name, default)| IndicatorParameterDescriptor {
                        name: name.clone(),
                        parameter_type: IndicatorParameterType::Number,
                        default: default.clone(),
                        min: None,
                        max: None,
                        options: None,
                    })
                    .collect(),
                outputs: (0..*output_count)
                    .map(|index| IndicatorOutputDescriptor {
                        name: format!("Output {}", index + 1),
                        index,
                        supports_style: true,
                    })
                    .collect(),
            };
        }
        let mut parameters = vec![IndicatorParameterDescriptor {
            name: "source".into(),
            parameter_type: IndicatorParameterType::Source,
            default: serde_json::json!(IndicatorInputSource::Close),
            min: None,
            max: None,
            options: None,
        }];
        let integer = |name: &str, default: usize| IndicatorParameterDescriptor {
            name: name.into(),
            parameter_type: IndicatorParameterType::Integer,
            default: serde_json::json!(default),
            min: Some(1.0),
            max: Some(1_000_000.0),
            options: None,
        };
        match *kind {
            IndicatorKind::Sma { period } | IndicatorKind::Ema { period } => {
                parameters.push(integer("period", period))
            }
            IndicatorKind::Volume {
                period,
                exponential,
            } => {
                parameters.push(integer("period", period));
                parameters.push(IndicatorParameterDescriptor {
                    name: "exponential".into(),
                    parameter_type: IndicatorParameterType::Boolean,
                    default: serde_json::json!(exponential),
                    min: None,
                    max: None,
                    options: None,
                });
                parameters.push(IndicatorParameterDescriptor {
                    name: "volume_source".into(),
                    parameter_type: IndicatorParameterType::Series,
                    default: serde_json::Value::Null,
                    min: None,
                    max: None,
                    options: None,
                });
            }
            IndicatorKind::Custom { .. } => unreachable!("custom schema handled above"),
        }
        let output_count = incremental_state(kind).output_count();
        IndicatorSchema {
            revision: INDICATOR_SCHEMA_REVISION,
            kind: indicator_kind_name(kind).into(),
            parameters,
            outputs: (0..output_count)
                .map(|index| IndicatorOutputDescriptor {
                    name: indicator_output_name(kind, index).into(),
                    index,
                    supports_style: true,
                })
                .collect(),
        }
    }

    /// Move output series into a fresh oscillator pane below everything (the public reference
    /// separate-pane default, reduced stretch).
    pub(crate) fn place_outputs_in_oscillator_pane(&mut self, ids: &[SeriesId]) {
        let restored_pane = self.study_restore_pane_cursor.take().and_then(|index| {
            if index > 0 && index < self.panes.len() {
                self.study_restore_pane_cursor = Some(index + 1);
                Some(index)
            } else {
                None
            }
        });
        let restored = restored_pane.is_some();
        let Some(pane) = restored_pane.or_else(|| self.add_pane(false)) else {
            return;
        };
        let stretch = self.separate_pane_stretch();
        if !restored && let Some(p) = self.panes.get_mut(pane) {
            p.stretch_factor = stretch;
        }
        for &id in ids {
            self.set_series_pane(id, pane, (!restored).then_some(stretch));
        }
    }

    /// Drop every indicator binding that reads from or writes to `id`, returning the output series
    /// ids those bindings owned so the caller can tombstone them alongside `id`. Used by
    /// `remove_series`: removing a source drops its derived indicators; removing an indicator's own
    /// output series drops the whole binding (and its sibling outputs).
    pub(crate) fn drop_indicators_touching(&mut self, id: SeriesId) -> Vec<SeriesId> {
        let mut dropped_outputs = Vec::new();
        self.indicators.retain(|binding| {
            let touches_removed = binding.source == id
                || binding.volume_source == Some(id)
                || binding.outputs.contains(&id)
                || dropped_outputs.contains(&binding.source)
                || binding
                    .volume_source
                    .is_some_and(|source| dropped_outputs.contains(&source));
            if touches_removed {
                dropped_outputs.extend(binding.outputs.iter().copied());
                false
            } else {
                true
            }
        });
        dropped_outputs
    }

    fn add_indicator(
        &mut self,
        source: SeriesId,
        source_input: IndicatorInputSource,
        kind: IndicatorKind,
        volume_source: Option<SeriesId>,
        mtf_interval_seconds: Option<u32>,
    ) -> Vec<SeriesId> {
        if self.series_entry(source).is_none()
            || match &kind {
                // The volume series may also be the source: its columns then follow traded
                // volume even where a presentation leaves the price rows as whitespace.
                IndicatorKind::Volume { .. } => volume_source.is_none_or(|id| {
                    self.series_entry(id)
                        .is_none_or(|series| !series.kind.stores_scalar_values())
                }),
                _ => volume_source.is_some(),
            }
            || match &kind {
                IndicatorKind::Sma { period }
                | IndicatorKind::Ema { period }
                | IndicatorKind::Volume { period, .. } => *period == 0,
                IndicatorKind::Custom { .. } => true,
            }
        {
            return Vec::new();
        }
        let runtime = incremental_state(&kind);
        let output_count = runtime.output_count();
        // Volume columns and their average are quantities, formatted like the volume they read.
        let format_source = match kind {
            IndicatorKind::Volume { .. } => volume_source.unwrap_or(source),
            _ => source,
        };
        let source_price_format = self.series_entry(format_source).map(|series| {
            (
                series.price_format.kind,
                series.price_format.precision,
                series.price_format.min_move,
            )
        });
        let ma_cycle_index = if is_moving_average_kind(&kind) {
            self.indicators
                .iter()
                .filter(|binding| binding.source == source && is_moving_average_kind(&binding.kind))
                .count()
        } else {
            0
        };
        let ids = (0..output_count)
            .map(|_| self.add_series(SeriesKind::Line))
            .collect::<Vec<_>>();
        // Indicator chrome defaults: no candle-close countdown (theirs is a line value, not a
        // bar close), the auto-generated name chip shows (platforms override the name through
        // the series `title` option — custom-script indicators will set their own), and each
        // output gets its semantic default palette and stroke width — every visual default remains overridable through ordinary series options.
        for (output_index, &id) in ids.iter().enumerate() {
            if let Some(s) = self.series.iter_mut().find(|s| s.id == id) {
                s.countdown_visible = false;
                s.title_visible = self.indicator_chrome.name_labels_visible;
                s.last_value_visible = self.indicator_chrome.value_labels_visible;
                s.price_line_visible = self.indicator_chrome.price_lines_visible;
                s.title = if let Some(interval) = mtf_interval_seconds {
                    format!(
                        "{} ({})",
                        indicator_output_title(&kind, output_index, self.language),
                        format_mtf_badge(interval)
                    )
                } else {
                    indicator_output_title(&kind, output_index, self.language)
                };
                if mtf_interval_seconds.is_some() {
                    s.line_type = LineType::WithSteps;
                }
                s.line_width = Some(indicator_default_line_width(&kind, output_index));
                s.default_line_color = indicator_default_color(&kind, output_index, ma_cycle_index);
                // The last-price pulse marks the traded series, never a derived study line.
                s.last_price_animation = false;
                if let Some((kind, precision, min_move)) = source_price_format {
                    s.price_format.kind = kind;
                    s.price_format.precision = precision;
                    s.price_format.min_move = min_move;
                }
            }
            self.adopt_scale_price_format(id);
        }
        self.indicators.push(IndicatorBinding {
            source,
            source_input,
            runtime: BindingRuntime::BuiltIn(Box::new(runtime)),
            kind,
            outputs: ids.clone(),
            volume_source,
            mtf_interval_seconds,
            source_generation: 0,
            volume_generation: None,
            inputs: BindingInputs::default(),
        });
        self.rebuild_indicator(self.indicators.len() - 1, 0, true);
        ids
    }

    pub(crate) fn recompute_indicators_for(&mut self, dependency: SeriesId) {
        self.indicator_changes.clear();
        self.indicator_changes.push((
            dependency,
            IndicatorChange {
                from: 0,
                previous_generation: 0,
                full_replace: true,
            },
        ));
        self.propagate_indicator_changes();
        self.sync_time_points();
        self.refresh_resampled_dependents(dependency);
    }

    pub(crate) fn recompute_all_indicators(&mut self) {
        self.indicator_changes.clear();
        for binding in &self.indicators {
            for dependency in [Some(binding.source), binding.volume_source]
                .into_iter()
                .flatten()
            {
                if !self
                    .indicator_changes
                    .iter()
                    .any(|(existing, _)| *existing == dependency)
                {
                    self.indicator_changes.push((
                        dependency,
                        IndicatorChange {
                            from: 0,
                            previous_generation: 0,
                            full_replace: true,
                        },
                    ));
                }
            }
        }
        self.propagate_indicator_changes();
        self.sync_time_points();
    }

    pub(crate) fn update_indicators_after_change(
        &mut self,
        dependency: SeriesId,
        change: IndicatorChange,
    ) {
        if let (Some(series), Some(generation)) = (
            self.series_entry(dependency),
            self.data.series_generation(dependency),
        ) {
            let from = if change.full_replace { 0 } else { change.from };
            series.heikin_ashi_cache.borrow_mut().note_change(
                change.previous_generation,
                generation,
                from,
            );
            if let Some(tpo) = series.tpo.as_ref() {
                tpo.cache
                    .borrow_mut()
                    .note_change(change.previous_generation, generation, from);
            }
        }
        self.indicator_changes.clear();
        self.indicator_changes.push((dependency, change));
        self.propagate_indicator_changes();
        self.sync_time_points();
        self.refresh_resampled_dependents(dependency);
    }

    pub(crate) fn propagate_indicator_changes(&mut self) {
        // Bindings are topological by construction: an indicator output must exist before it can
        // be selected as a later indicator's source. One forward pass therefore updates direct
        // dependencies and every downstream chain without repeatedly scanning the whole graph.
        for index in 0..self.indicators.len() {
            let update = {
                let binding = &self.indicators[index];
                self.indicator_changes
                    .iter()
                    .filter_map(|&(dependency, change)| {
                        let (tracked, from) = if binding.source == dependency {
                            (binding.source_generation, change.from)
                        } else if binding.volume_source == Some(dependency) {
                            (
                                binding.volume_generation.unwrap_or(0),
                                self.volume_change_source_row(
                                    binding.source,
                                    dependency,
                                    change.from,
                                ),
                            )
                        } else {
                            return None;
                        };
                        let stale = tracked != change.previous_generation;
                        Some((if stale { 0 } else { from }, change.full_replace || stale))
                    })
                    .reduce(|left, right| (left.0.min(right.0), left.1 || right.1))
            };
            if let Some((from, full_replace)) = update {
                let changes = self.rebuild_indicator(index, from, full_replace);
                self.indicator_changes.extend(changes.into_iter().flatten());
            }
        }
    }

    /// First source row whose aligned volume may differ after the volume series changed from its
    /// own row `volume_from`. Volume rows keep their own timeline, so the row numbers differ when
    /// the two series do not share every timestamp.
    fn volume_change_source_row(
        &self,
        source: SeriesId,
        volume: SeriesId,
        volume_from: usize,
    ) -> usize {
        let (Some((source_times, _)), Some((volume_times, _))) =
            (self.data.series_data(source), self.data.series_data(volume))
        else {
            return 0;
        };
        volume_times[..volume_from.min(volume_times.len())]
            .last()
            .map_or(0, |&unchanged| {
                source_times.partition_point(|&time| time <= unchanged)
            })
    }

    fn rebuild_mtf_indicator(
        &mut self,
        index: usize,
        interval_seconds: u32,
        outputs: [Option<SeriesId>; aeris_charts_indicators::MAX_OUTPUTS],
    ) -> [Option<(SeriesId, IndicatorChange)>; aeris_charts_indicators::MAX_OUTPUTS] {
        let mut changes = [None; aeris_charts_indicators::MAX_OUTPUTS];
        let source = self.indicators[index].source;
        let source_input = self.indicators[index].source_input;
        let volume_source = self.indicators[index].volume_source;
        let kind = self.indicators[index].kind.clone();
        let source_generation = self.data.series_generation(source).unwrap_or(0);
        let volume_generation = volume_source.and_then(|id| self.data.series_generation(id));
        let Some((ltf_times, ltf_values)) = self.data.series_data(source) else {
            return changes;
        };
        let ltf_len = ltf_times.len();
        let interval = i64::from(interval_seconds.max(1));
        // Missing volume counts as no volume.
        let missing_volume = 0.0;
        let volume_data = volume_source
            .and_then(|id| self.data.series_data(id))
            .map(|(t, v)| (t, v[3]));

        // 1. Aggregate LTF rows into UTC-aligned HTF buckets.
        let mut htf_times: Vec<i64> = Vec::new();
        let mut htf_ends: Vec<i64> = Vec::new();
        let mut htf_open: Vec<f64> = Vec::new();
        let mut htf_high: Vec<f64> = Vec::new();
        let mut htf_low: Vec<f64> = Vec::new();
        let mut htf_close: Vec<f64> = Vec::new();
        let mut htf_vol: Vec<f64> = Vec::new();
        let mut vol_row = 0usize;
        for row in 0..ltf_len {
            let t = ltf_times[row];
            let (o, h, l, c) = (
                ltf_values[0][row],
                ltf_values[1][row],
                ltf_values[2][row],
                ltf_values[3][row],
            );
            if !o.is_finite() || !h.is_finite() || !l.is_finite() || !c.is_finite() {
                continue;
            }
            let bar_vol = if let Some((vt, vv)) = volume_data {
                while vol_row < vt.len() && vt[vol_row] < t {
                    vol_row += 1;
                }
                if vt.get(vol_row) == Some(&t) {
                    vv.get(vol_row)
                        .copied()
                        .filter(|v| v.is_finite())
                        .unwrap_or(missing_volume)
                        .max(0.0)
                } else {
                    missing_volume
                }
            } else {
                missing_volume
            };
            let bucket_start = t.div_euclid(interval) * interval;
            if htf_times.last() == Some(&bucket_start) {
                let last = htf_times.len() - 1;
                htf_high[last] = htf_high[last].max(h);
                htf_low[last] = htf_low[last].min(l);
                htf_close[last] = c;
                htf_vol[last] += bar_vol;
            } else {
                htf_times.push(bucket_start);
                htf_ends.push(bucket_start.saturating_add(interval));
                htf_open.push(o);
                htf_high.push(h);
                htf_low.push(l);
                htf_close.push(c);
                htf_vol.push(bar_vol);
            }
        }
        let htf_len = htf_times.len();

        // 2. Compute HTF indicator columns.
        let htf_selected: Vec<f64> = match derived_price(source_input) {
            Some(f) => (0..htf_len)
                .map(|i| f([htf_open[i], htf_high[i], htf_low[i], htf_close[i]]))
                .collect(),
            None => match source_input {
                IndicatorInputSource::Open => htf_open.clone(),
                IndicatorInputSource::High => htf_high.clone(),
                IndicatorInputSource::Low => htf_low.clone(),
                _ => htf_close.clone(),
            },
        };
        let htf_input = aeris_charts_indicators::IndicatorInput {
            times: &htf_times,
            open: &htf_open,
            high: &htf_high,
            low: &htf_low,
            close: &htf_selected,
            volume: if volume_source.is_some() {
                &htf_vol
            } else {
                &[]
            },
        };
        let output_count = outputs.iter().filter(|o| o.is_some()).count();
        let mut htf_cols: Vec<Vec<f64>> = vec![vec![f64::NAN; htf_len]; output_count];
        {
            let mut state = incremental_state(&kind);
            state.rebuild_from(htf_input, 0);
            for (slot, col) in htf_cols.iter_mut().enumerate() {
                let start = state.output_from(slot);
                for (offset, &value) in state.output(slot).iter().enumerate() {
                    if let Some(dst) = col.get_mut(start + offset) {
                        *dst = value;
                    }
                }
            }
        }

        // 3. Project ONLY completed HTF bars onto LTF rows (zero lookahead / non-repainting).
        let mut completed_for_ltf: Vec<Option<usize>> = Vec::with_capacity(ltf_len);
        let mut htf_cursor = 0usize;
        for &t in ltf_times {
            while htf_cursor < htf_ends.len() && htf_ends[htf_cursor] <= t {
                htf_cursor += 1;
            }
            completed_for_ltf.push(htf_cursor.checked_sub(1));
        }
        {
            let binding = &mut self.indicators[index];
            binding.source_generation = source_generation;
            binding.volume_generation = volume_generation;
        }

        for (output_index, output) in outputs.iter().flatten().copied().enumerate() {
            let previous_generation = self.data.series_generation(output).unwrap_or(0);
            let mut projected: Vec<f64> = completed_for_ltf
                .iter()
                .map(|completed| {
                    completed
                        .and_then(|c| htf_cols[output_index].get(c).copied())
                        .unwrap_or(f64::NAN)
                })
                .collect();
            let first = projected
                .iter()
                .position(|value| !value.is_nan())
                .unwrap_or(projected.len());
            projected.drain(..first);
            self.data
                .set_single_data_aligned(output, source, first, projected);
            if self.data.series_generation(output).unwrap_or(0) != previous_generation {
                changes[output_index] = Some((
                    output,
                    IndicatorChange {
                        from: 0,
                        previous_generation,
                        full_replace: true,
                    },
                ));
            }
        }
        changes
    }

    pub(crate) fn rebuild_indicator(
        &mut self,
        index: usize,
        from: usize,
        full_replace: bool,
    ) -> [Option<(SeriesId, IndicatorChange)>; aeris_charts_indicators::MAX_OUTPUTS] {
        let mut changes = [None; aeris_charts_indicators::MAX_OUTPUTS];
        let outputs: [Option<SeriesId>; aeris_charts_indicators::MAX_OUTPUTS] =
            std::array::from_fn(|slot| self.indicators[index].outputs.get(slot).copied());
        for &output in outputs.iter().flatten() {
            self.invalidate_frame_series(output);
        }

        let source = self.indicators[index].source;
        let source_input = self.indicators[index].source_input;
        let volume_source = self.indicators[index].volume_source;
        let source_generation = self.data.series_generation(source).unwrap_or(0);
        if let Some(interval_seconds) = self.indicators[index].mtf_interval_seconds {
            return self.rebuild_mtf_indicator(index, interval_seconds, outputs);
        }
        if matches!(self.indicators[index].runtime, BindingRuntime::Custom(_)) {
            return self.rebuild_custom_indicator(index, from, full_replace, outputs);
        }
        let leading_source = {
            let Some((times, values)) = self.data.series_data(source) else {
                return changes;
            };
            let binding = &mut self.indicators[index];
            // Missing volume counts as no volume.
            let missing_volume = 0.0;
            binding.inputs.refresh(
                if full_replace { 0 } else { from },
                source_input,
                times,
                values,
                volume_source
                    .and_then(|id| self.data.series_data(id))
                    .map(|(volume_times, volume)| (volume_times, volume[3])),
                missing_volume,
            );
            let selected_close = binding.inputs.close(source_input, values);
            let volume = binding.inputs.volume();
            // A leading source gap is not a sample, nor may it contribute a phantom
            // previous bar to formulas with a prior-close reference.
            let first_source = binding.inputs.leading().unwrap_or(times.len());
            let reset = full_replace || from <= first_source;
            if reset {
                binding.runtime =
                    BindingRuntime::BuiltIn(Box::new(incremental_state(&binding.kind)));
            }
            binding.runtime.built_in().rebuild_from(
                aeris_charts_indicators::IndicatorInput {
                    times: &times[first_source..],
                    open: &values[0][first_source..],
                    high: &values[1][first_source..],
                    low: &values[2][first_source..],
                    close: &selected_close[first_source..],
                    volume: volume.get(first_source..).unwrap_or(&[]),
                },
                if reset { 0 } else { from - first_source },
            );
            first_source
        };
        self.indicators[index].source_generation = source_generation;
        self.indicators[index].volume_generation =
            volume_source.and_then(|id| self.data.series_generation(id));

        for (output_index, output) in outputs.iter().flatten().copied().enumerate() {
            let previous_generation = self.data.series_generation(output).unwrap_or(0);
            let source_from = leading_source
                + self.indicators[index]
                    .runtime
                    .built_in()
                    .output_from(output_index);
            let existing_start = self
                .data
                .series_data(output)
                .and_then(|(output_times, _)| output_times.first().copied())
                .and_then(|first| {
                    self.data
                        .series_data(source)
                        .and_then(|(times, _)| times.binary_search(&first).ok())
                })
                .unwrap_or_else(|| {
                    self.data
                        .series_data(source)
                        .map_or(0, |(times, _)| times.len())
                });
            let output_replace =
                full_replace || from <= existing_start || source_from <= existing_start;
            let output_from = if output_replace {
                let mut values = self.indicators[index]
                    .runtime
                    .built_in()
                    .take_output(output_index);
                let first = values
                    .iter()
                    .position(|value| !value.is_nan())
                    .unwrap_or(values.len());
                values.drain(..first);
                self.data
                    .set_single_data_aligned(output, source, source_from + first, values);
                0
            } else {
                let values = self.indicators[index]
                    .runtime
                    .built_in()
                    .output(output_index);
                self.data
                    .update_single_aligned(output, source, source_from, values)
                    .expect("indicator output remains aligned to its source")
            };
            if self.data.series_generation(output).unwrap_or(0) != previous_generation {
                changes[output_index] = Some((
                    output,
                    IndicatorChange {
                        from: output_from,
                        previous_generation,
                        full_replace: output_replace,
                    },
                ));
            }
        }

        self.indicators[index]
            .runtime
            .built_in()
            .release_transfer_capacity();
        changes
    }
}

fn momentum_histogram_colors(values: &[f64], market: crate::frame::MarketColors) -> Vec<u32> {
    let mut colors = Vec::with_capacity(values.len());
    let mut previous = None;
    for &value in values {
        if value.is_finite() {
            colors.push(momentum_histogram_color(value, previous, market));
            previous = Some(value);
        } else {
            colors.push(aeris_charts_core::model::data_layer::POINT_COLOR_ABSENT);
            previous = None;
        }
    }
    colors
}

fn indicator_kind_name(kind: &IndicatorKind) -> &'static str {
    match kind {
        IndicatorKind::Sma { .. } => "sma",
        IndicatorKind::Ema { .. } => "ema",
        IndicatorKind::Volume { .. } => "volume",
        IndicatorKind::Custom { .. } => "custom",
    }
}

pub(crate) fn incremental_state(kind: &IndicatorKind) -> aeris_charts_indicators::IncrementalState {
    match *kind {
        IndicatorKind::Sma { period } => aeris_charts_indicators::IncrementalState::sma(period),
        IndicatorKind::Ema { period } => aeris_charts_indicators::IncrementalState::ema(period),
        IndicatorKind::Volume {
            period,
            exponential,
        } => aeris_charts_indicators::IncrementalState::volume(period, exponential),
        IndicatorKind::Custom { .. } => unreachable!("custom runtime is dispatched separately"),
    }
}

/// Four-state momentum palette: strong when moving away from zero, weak when falling back toward
/// it (industry-standard). Packed `0xRRGGBBAA`.
fn momentum_histogram_color(
    value: f64,
    previous: Option<f64>,
    market: crate::frame::MarketColors,
) -> u32 {
    let rising = previous.is_none_or(|previous| value >= previous);
    let color = if value >= 0.0 {
        if rising {
            market.up.solid()
        } else {
            market.volume_up()
        }
    } else if rising {
        market.volume_down()
    } else {
        market.down.solid()
    };
    color.0
}

/// Compact human-readable timeframe badge for MTF indicator titles (e.g. `15m`, `1H`, `4H`, `1D`).
pub(crate) fn format_mtf_badge(interval_seconds: u32) -> String {
    if interval_seconds >= 604_800 && interval_seconds.is_multiple_of(604_800) {
        format!("{}W", interval_seconds / 604_800)
    } else if interval_seconds >= 86_400 && interval_seconds.is_multiple_of(86_400) {
        format!("{}D", interval_seconds / 86_400)
    } else if interval_seconds >= 3_600 && interval_seconds.is_multiple_of(3_600) {
        format!("{}H", interval_seconds / 3_600)
    } else if interval_seconds >= 60 && interval_seconds.is_multiple_of(60) {
        format!("{}m", interval_seconds / 60)
    } else {
        format!("{interval_seconds}s")
    }
}

/// The auto-generated indicator name behind the (hidden-by-default) name chip — what
/// the public reference shows in its indicator legend ("SMA 20", "MACD 12 26 9") — in the
/// chart's display language. Platforms can read it via the series options or override it with
/// their own `title`; a custom study keeps its host type id.
pub(crate) fn indicator_title(kind: &IndicatorKind, language: ChartLanguage) -> String {
    use crate::text::indicators as t;
    let period_only = |template: crate::text::Template, period: &usize| {
        template.format(language, &[("period", period)])
    };
    match kind {
        IndicatorKind::Sma { period } => period_only(t::SMA, period),
        IndicatorKind::Ema { period } => period_only(t::EMA, period),
        IndicatorKind::Volume { .. } => t::VOLUME.text(language).to_string(),
        IndicatorKind::Custom { type_id, .. } => type_id.clone(),
    }
}

/// The title an indicator output series receives at bind time, in the chart's display language.
pub(crate) fn indicator_output_title(
    kind: &IndicatorKind,
    output_index: usize,
    language: ChartLanguage,
) -> String {
    use crate::text::indicators as t;
    match kind {
        IndicatorKind::Volume {
            period,
            exponential,
        } if output_index == 1 => t::VOLUME_AVERAGE.format(
            language,
            &[
                ("average", &if *exponential { "EMA" } else { "SMA" }),
                ("period", period),
            ],
        ),
        _ => indicator_title(kind, language),
    }
}

/// The localized display label of one output (`"Upper"`/`"Верхняя"`, `"Signal"`/`"Сигнал"`),
/// for legends and host chrome in the chart's display language. This is a presentation string:
/// the stable schema identifier stays [`IndicatorOutputDescriptor::name`], and English shows
/// that identifier itself. Acronym labels (`RSI`, `%K`, `R1`) are language-neutral and pass
/// through.
pub fn indicator_output_label(
    kind: &IndicatorKind,
    output_index: usize,
    language: ChartLanguage,
) -> String {
    use crate::text::indicators as t;
    let phrase = match (kind, output_index) {
        (IndicatorKind::Volume { .. }, 0) => t::OUTPUT_VOLUME,
        _ => return indicator_output_name(kind, output_index).to_string(),
    };
    phrase.text(language).to_string()
}

pub(crate) fn indicator_output_style(series: &SeriesEntry) -> IndicatorOutputStyle {
    IndicatorOutputStyle {
        visible: series.visible,
        line_color: series.line_color.clone(),
        line_width: series.line_width,
        line_style: series.line_style,
        point_markers: series.point_markers,
        up_color: series.up_color.clone(),
        down_color: series.down_color.clone(),
        area_top_color: series.area_top_color.clone(),
        area_bottom_color: series.area_bottom_color.clone(),
    }
}

/// Whether every width, line style, and color in a host style is acceptable, checked before any
/// series state changes.
pub(crate) fn output_style_is_valid(style: &IndicatorOutputStyle) -> bool {
    style
        .line_width
        .is_none_or(|width| width.is_finite() && width > 0.0)
        && style.line_style <= 4
        && style_color_is_valid(style.line_color.as_deref())
        && style_color_is_valid(style.up_color.as_deref())
        && style_color_is_valid(style.down_color.as_deref())
        && style_color_is_valid(style.area_top_color.as_deref())
        && style_color_is_valid(style.area_bottom_color.as_deref())
}

fn style_color_is_valid(value: Option<&str>) -> bool {
    value.is_none_or(|value| {
        value.len() <= 256 && aeris_charts_render::color::Color::parse_css(value).is_some()
    })
}

fn indicator_output_name(kind: &IndicatorKind, output_index: usize) -> &'static str {
    match kind {
        IndicatorKind::Sma { .. } => "SMA",
        IndicatorKind::Ema { .. } => "EMA",
        IndicatorKind::Volume { .. } => ["Volume", "MA"][output_index],
        IndicatorKind::Custom { .. } => "Custom",
    }
}

#[cfg(test)]
mod schema_revision_tests {
    use super::*;

    #[test]
    fn schema_revision_two_exposes_only_choice_options() {
        assert_eq!(INDICATOR_SCHEMA_REVISION, 2);
        let choice =
            IndicatorParameterDescriptor::choice("calendar", "host", &["utc", "host"]).unwrap();
        assert_eq!(
            choice.options.as_deref(),
            Some(&["utc".into(), "host".into()][..])
        );
        assert_eq!(choice.default, serde_json::json!("host"));
        assert!(
            IndicatorParameterDescriptor::choice("calendar", "local", &["utc", "host"]).is_none()
        );
        let schema = ChartEngine::indicator_schema(&IndicatorKind::Sma { period: 14 });
        assert_eq!(schema.revision, 2);
        assert!(
            schema
                .parameters
                .iter()
                .all(|parameter| parameter.options.is_none())
        );
    }
}

#[cfg(test)]
mod schema_mapping_tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn named_schema_uses_canonical_defaults_and_rejects_removed_kinds() {
        for (name, expected) in [
            ("sma", json!({"period":14})),
            ("ema", json!({"period":14})),
            ("volume", json!({"period":14,"exponential":true})),
        ] {
            let definition = IndicatorKind::schema_definition(name, 14, 2.0).unwrap();
            let schema = ChartEngine::indicator_schema(&definition);
            assert_eq!(schema.kind, name);
            let actual: serde_json::Map<String, Value> = schema
                .parameters
                .into_iter()
                .filter(|parameter| parameter.name != "source" && parameter.name != "volume_source")
                .map(|parameter| (parameter.name, parameter.default))
                .collect();
            let expected = expected.as_object().unwrap();
            for (parameter, default) in expected {
                assert_eq!(actual.get(parameter), Some(default), "{name}.{parameter}");
            }
            assert_eq!(actual.len(), expected.len(), "{name}");
        }
        assert_eq!(
            IndicatorKind::schema_definition("sma", 21, 2.0),
            Some(IndicatorKind::Sma { period: 21 })
        );
        for removed in [
            "unknown",
            "rsi",
            "macd",
            "bollinger",
            "vwap",
            "pivot_points",
            "aroon",
        ] {
            assert!(
                IndicatorKind::schema_definition(removed, 14, 2.0).is_none(),
                "{removed}"
            );
        }
    }

    #[test]
    fn volume_indicator_defaults_to_separate_pane() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let volume = chart.add_series(SeriesKind::Histogram);
        let times = [1.0, 2.0, 3.0, 4.0];
        let prices = [100.0, 102.0, 101.0, 103.0];
        let vols = [10.0, 20.0, 15.0, 25.0];
        chart
            .set_series_data(0, &times, &prices, &prices, &prices, &prices)
            .unwrap();
        chart
            .set_series_data(volume, &times, &vols, &vols, &vols, &vols)
            .unwrap();
        let outputs = chart.add_volume(0, volume, 2);
        assert_eq!(outputs.len(), 2);
        assert_eq!(
            chart.indicator_binding_pane(outputs[0]),
            Some(IndicatorPane::Separate)
        );
        assert_ne!(
            chart.series_entry(outputs[0]).unwrap().pane_index,
            chart.series_entry(0).unwrap().pane_index
        );
        assert_eq!(
            chart.series_entry(outputs[0]).unwrap().pane_index,
            chart.series_entry(outputs[1]).unwrap().pane_index
        );
    }
}
