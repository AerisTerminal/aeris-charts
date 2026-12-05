//! Engine-owned financial legend grouping and value projection.

use crate::{ChartEngine, SeriesId, SeriesValueSnapshot};
use std::collections::HashSet;

const MAX_HOST_LEGEND_SERIES: usize = 16;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FinancialLegendIdentity {
    Primary,
    Host(u64),
    Indicator(SeriesId),
    ExternalStudy(u64),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FinancialLegendTone {
    #[default]
    Neutral,
    Bullish,
    Bearish,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FinancialLegendValue {
    pub text: String,
    pub color: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FinancialLegendRow {
    pub identity: FinancialLegendIdentity,
    pub first_series_id: SeriesId,
    pub pane: usize,
    pub title: String,
    pub values: Vec<FinancialLegendValue>,
    pub tone: FinancialLegendTone,
    pub visible: bool,
    pub settings_available: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct HostLegendSeries<'a> {
    pub identity: u64,
    pub series_id: SeriesId,
    pub title: &'a str,
    pub settings_available: bool,
    /// Use the primary OHLC direction for product series whose value follows the active bar.
    pub tone_from_primary: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct FinancialLegendRequest<'a> {
    pub logical_index: Option<i64>,
    pub primary_title: &'a str,
    pub show_primary_ohlc: bool,
    /// Series whose bar values the primary row reads out, such as a footprint drawn over a
    /// whitespace primary. `None` reads the primary itself.
    pub primary_values_series: Option<SeriesId>,
    /// Product series placed before native indicator groups, such as volume.
    pub leading_series: &'a [HostLegendSeries<'a>],
    /// Product series placed after native indicator groups, such as order-flow studies.
    pub trailing_series: &'a [HostLegendSeries<'a>],
}

impl ChartEngine {
    /// Produce one ordered financial legend model from canonical series, indicator bindings,
    /// external-study groups, and a bounded list of explicitly product-owned series roles.
    #[must_use]
    pub fn financial_legend(&self, request: FinancialLegendRequest<'_>) -> Vec<FinancialLegendRow> {
        let snapshots = self.value_snapshot(request.logical_index);
        let mut rows = Vec::new();
        let values_series = request.primary_values_series.unwrap_or(0);
        if let Some(primary) = self.series_entry(0) {
            let snapshot = snapshot_for(&snapshots, values_series);
            rows.push(FinancialLegendRow {
                identity: FinancialLegendIdentity::Primary,
                first_series_id: 0,
                pane: primary.pane_index,
                title: if request.primary_title.is_empty() {
                    if primary.title.is_empty() {
                        crate::text::legend::ASSET.text(self.language).to_string()
                    } else {
                        primary.title.clone()
                    }
                } else {
                    request.primary_title.to_string()
                },
                values: if primary.visible && request.show_primary_ohlc {
                    snapshot.map_or_else(Vec::new, |snapshot| ohlc_values(self.language, snapshot))
                } else {
                    Vec::new()
                },
                tone: snapshot.map_or(FinancialLegendTone::Neutral, snapshot_tone),
                visible: primary.visible,
                settings_available: false,
            });
        }
        append_host_rows(
            self,
            &snapshots,
            values_series,
            request.leading_series,
            &mut rows,
        );

        let mut emitted_bindings = HashSet::new();
        for &series_id in self.series_order() {
            let Some(info) = self.indicator_info(series_id) else {
                continue;
            };
            if !emitted_bindings.insert(info.binding_id) {
                continue;
            }
            // Output order, not storage-slot order: a reinstalled binding can reuse freed slots
            // in any order, and the row is titled after its first output.
            let outputs = self
                .indicators
                .iter()
                .find(|binding| binding.outputs.first() == Some(&info.binding_id))
                .map_or_else(Vec::new, |binding| {
                    binding
                        .outputs
                        .iter()
                        .filter_map(|&output| self.series_entry(output))
                        .collect::<Vec<_>>()
                });
            let Some(first) = outputs.first() else {
                continue;
            };
            let visible = outputs.iter().any(|series| series.visible);
            let values = if visible {
                outputs
                    .iter()
                    .filter(|series| series.visible)
                    .filter_map(|series| {
                        let output = self.indicator_info(series.id)?;
                        let value = snapshot_value(&snapshots, series.id)?;
                        // Volume columns read by their color alone.
                        let unlabeled = output.kind == "volume";
                        Some(FinancialLegendValue {
                            text: if output.output_count > 1 && !unlabeled {
                                format!("{} {value}", output.output_label)
                            } else {
                                value
                            },
                            color: Some(
                                histogram_value_color(self, &snapshots, series.id).unwrap_or_else(
                                    || {
                                        crate::frame::series_stroke_color(
                                            series,
                                            self.market_colors(),
                                            self.surface_theme(),
                                        )
                                        .to_css()
                                    },
                                ),
                            ),
                        })
                    })
                    .collect()
            } else {
                Vec::new()
            };
            rows.push(FinancialLegendRow {
                identity: FinancialLegendIdentity::Indicator(info.binding_id),
                first_series_id: first.id,
                pane: first.pane_index,
                title: first.title.clone(),
                values,
                tone: FinancialLegendTone::Neutral,
                visible,
                settings_available: false,
            });
        }

        append_host_rows(
            self,
            &snapshots,
            values_series,
            request.trailing_series,
            &mut rows,
        );

        let outputs = self.external_study_outputs();
        let market = self.market_colors();
        let mut emitted_studies = HashSet::new();
        for output in &outputs {
            if !emitted_studies.insert(output.study_id) {
                continue;
            }
            let group = outputs
                .iter()
                .filter(|candidate| candidate.study_id == output.study_id)
                .filter_map(|candidate| {
                    self.series_entry(candidate.series_id)
                        .map(|series| (candidate, series))
                })
                .collect::<Vec<_>>();
            let Some((first_output, first_series)) = group.first().copied() else {
                continue;
            };
            // The row's eye follows the whole-study toggle; an output hidden through its own style
            // only drops its value.
            let visible = self
                .external_study_visible(output.study_id)
                .unwrap_or(false);
            let is_open_interest = self.is_open_interest_study(output.study_id);
            let is_liquidations = self.is_liquidation_study(output.study_id);
            let oi_snapshot = is_open_interest
                .then(|| snapshot_for(&snapshots, first_output.series_id))
                .flatten();
            let tone = oi_snapshot.map_or(FinancialLegendTone::Neutral, snapshot_tone);
            let values = if visible {
                if is_open_interest {
                    if first_series.visible {
                        if matches!(
                            first_series.kind,
                            crate::SeriesKind::Candlestick | crate::SeriesKind::Bar
                        ) {
                            oi_snapshot.map_or_else(Vec::new, |snapshot| {
                                let color = match tone {
                                    FinancialLegendTone::Bullish => Some(
                                        first_series
                                            .up_color
                                            .clone()
                                            .unwrap_or_else(|| market.up.to_css()),
                                    ),
                                    FinancialLegendTone::Bearish => Some(
                                        first_series
                                            .down_color
                                            .clone()
                                            .unwrap_or_else(|| market.down.to_css()),
                                    ),
                                    FinancialLegendTone::Neutral => None,
                                };
                                ohlc_values(self.language, snapshot)
                                    .into_iter()
                                    .map(|mut value| {
                                        value.color = color.clone();
                                        value
                                    })
                                    .collect()
                            })
                        } else {
                            snapshot_value(&snapshots, first_output.series_id).map_or_else(
                                Vec::new,
                                |text| {
                                    vec![FinancialLegendValue {
                                        text,
                                        color: Some(
                                            first_series.line_color.clone().unwrap_or_else(|| {
                                                crate::frame::series_stroke_color(
                                                    first_series,
                                                    market,
                                                    self.surface_theme(),
                                                )
                                                .to_css()
                                            }),
                                        ),
                                    }]
                                },
                            )
                        }
                    } else {
                        Vec::new()
                    }
                } else if is_liquidations {
                    if let (Some(options), Some((short, long))) = (
                        self.liquidation_options(output.study_id),
                        self.liquidation_bar_values_at(output.study_id, request.logical_index),
                    ) {
                        let short_color = options.short_color.unwrap_or(market.up).to_css();
                        let long_color = options.long_color.unwrap_or(market.down).to_css();
                        match options.style {
                            crate::LiquidationStyle::Net => {
                                let net = short - long;
                                let formatted = self.format_series_resolved(first_series, net);
                                let label = crate::text::legend::NET.text(self.language);
                                vec![FinancialLegendValue {
                                    text: format!("{label} {formatted}"),
                                    color: Some(if net >= 0.0 { short_color } else { long_color }),
                                }]
                            }
                            crate::LiquidationStyle::Split | crate::LiquidationStyle::Stacked => {
                                let short_label = crate::text::legend::SHORTS.text(self.language);
                                let long_label = crate::text::legend::LONGS.text(self.language);
                                let short_text = self.format_series_resolved(first_series, short);
                                let long_text = self.format_series_resolved(first_series, long);
                                vec![
                                    FinancialLegendValue {
                                        text: format!("{short_label} {short_text}"),
                                        color: Some(short_color),
                                    },
                                    FinancialLegendValue {
                                        text: format!("{long_label} {long_text}"),
                                        color: Some(long_color),
                                    },
                                ]
                            }
                        }
                    } else {
                        Vec::new()
                    }
                } else {
                    group
                        .iter()
                        .filter(|(_, series)| series.visible)
                        .filter_map(|(candidate, series)| {
                            let value = snapshot_value(&snapshots, candidate.series_id)?;
                            Some(FinancialLegendValue {
                                text: candidate
                                    .legend_label
                                    .as_ref()
                                    .map_or(value.clone(), |label| format!("{label} {value}")),
                                color: Some(series.line_color.clone().unwrap_or_else(|| {
                                    crate::frame::series_stroke_color(
                                        series,
                                        market,
                                        self.surface_theme(),
                                    )
                                    .to_css()
                                })),
                            })
                        })
                        .collect()
                }
            } else {
                Vec::new()
            };
            rows.push(FinancialLegendRow {
                identity: FinancialLegendIdentity::ExternalStudy(output.study_id),
                first_series_id: first_output.series_id,
                pane: first_series.pane_index,
                title: if self.is_options_volume_study(output.study_id) {
                    crate::text::legend::OPTIONS_VOLUME
                        .text(self.language)
                        .to_owned()
                } else if is_open_interest {
                    crate::text::legend::OPEN_INTEREST
                        .text(self.language)
                        .to_owned()
                } else if is_liquidations {
                    crate::text::legend::LIQUIDATIONS
                        .text(self.language)
                        .to_owned()
                } else {
                    first_series.title.clone()
                },
                values,
                tone,
                visible,
                settings_available: group
                    .iter()
                    .any(|(candidate, _)| candidate.settings_available),
            });
        }
        rows
    }
}

fn append_host_rows(
    chart: &ChartEngine,
    snapshots: &[SeriesValueSnapshot],
    primary_values_series: SeriesId,
    descriptors: &[HostLegendSeries<'_>],
    rows: &mut Vec<FinancialLegendRow>,
) {
    for descriptor in descriptors.iter().take(MAX_HOST_LEGEND_SERIES) {
        let Some(series) = chart.series_entry(descriptor.series_id) else {
            continue;
        };
        let color = histogram_value_color(chart, snapshots, series.id);
        rows.push(FinancialLegendRow {
            identity: FinancialLegendIdentity::Host(descriptor.identity),
            first_series_id: series.id,
            pane: series.pane_index,
            title: descriptor.title.to_string(),
            values: if series.visible {
                snapshot_value(snapshots, series.id)
                    .map_or_else(Vec::new, |text| vec![FinancialLegendValue { text, color }])
            } else {
                Vec::new()
            },
            tone: if descriptor.tone_from_primary {
                snapshot_for(snapshots, primary_values_series)
                    .map_or(FinancialLegendTone::Neutral, snapshot_tone)
            } else {
                FinancialLegendTone::Neutral
            },
            visible: series.visible,
            settings_available: descriptor.settings_available,
        });
    }
}

/// A histogram value reads in its column's hue, so an up/down volume legend follows the volume
/// columns rather than the price bars. The column's fill alpha is a drawing strength, not part of
/// the hue, and would leave the text faint. `None` for any other series kind.
fn histogram_value_color(
    chart: &ChartEngine,
    snapshots: &[SeriesValueSnapshot],
    series_id: SeriesId,
) -> Option<String> {
    snapshot_for(snapshots, series_id)
        .and_then(|snapshot| snapshot.logical_index)
        .and_then(|index| chart.histogram_column_color_at(series_id, index))
        .map(|color| color.to_hex())
}

fn snapshot_for(
    snapshots: &[SeriesValueSnapshot],
    series_id: SeriesId,
) -> Option<&SeriesValueSnapshot> {
    snapshots
        .iter()
        .find(|snapshot| snapshot.series_id == series_id)
}

fn snapshot_value(snapshots: &[SeriesValueSnapshot], series_id: SeriesId) -> Option<String> {
    let snapshot = snapshot_for(snapshots, series_id)?;
    snapshot
        .formatted_value
        .as_ref()
        .or(snapshot.formatted_close.as_ref())
        .filter(|value| !value.is_empty())
        .cloned()
}

fn ohlc_values(
    language: aeris_charts_core::language::ChartLanguage,
    snapshot: &SeriesValueSnapshot,
) -> Vec<FinancialLegendValue> {
    let [open, high, low, close] = crate::text::ohlc_labels(language);
    [
        (open, &snapshot.formatted_open),
        (high, &snapshot.formatted_high),
        (low, &snapshot.formatted_low),
        (close, &snapshot.formatted_close),
    ]
    .into_iter()
    .map(|(label, value)| FinancialLegendValue {
        text: format!("{label} {}", value.as_deref().unwrap_or("--")),
        color: None,
    })
    .collect()
}

fn snapshot_tone(snapshot: &SeriesValueSnapshot) -> FinancialLegendTone {
    match (snapshot.open, snapshot.close) {
        (Some(open), Some(close)) if close >= open => FinancialLegendTone::Bullish,
        (Some(_), Some(_)) => FinancialLegendTone::Bearish,
        _ => FinancialLegendTone::Neutral,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SeriesKind;

    #[test]
    fn financial_legend_groups_primary_host_series_and_native_outputs() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        chart
            .set_series_data(
                0,
                &[1.0, 2.0, 3.0],
                &[10.0, 11.0, 12.0],
                &[12.0, 13.0, 14.0],
                &[9.0, 10.0, 11.0],
                &[11.0, 12.0, 13.0],
            )
            .unwrap();
        let volume = chart.add_series(SeriesKind::Histogram);
        chart
            .set_series_data(
                volume,
                &[1.0, 2.0, 3.0],
                &[100.0, 120.0, 140.0],
                &[100.0, 120.0, 140.0],
                &[100.0, 120.0, 140.0],
                &[100.0, 120.0, 140.0],
            )
            .unwrap();
        let sma = chart.add_sma(0, 2).unwrap();
        let request = FinancialLegendRequest {
            logical_index: None,
            primary_title: "BTCUSD",
            show_primary_ohlc: true,
            primary_values_series: None,
            leading_series: &[HostLegendSeries {
                identity: 7,
                series_id: volume,
                title: "Volume",
                settings_available: false,
                tone_from_primary: true,
            }],
            trailing_series: &[],
        };

        let rows = chart.financial_legend(request);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].identity, FinancialLegendIdentity::Primary);
        assert_eq!(rows[0].title, "BTCUSD");
        assert_eq!(rows[0].values.len(), 4);
        assert_eq!(rows[0].tone, FinancialLegendTone::Bullish);
        assert_eq!(rows[1].identity, FinancialLegendIdentity::Host(7));
        assert_eq!(rows[1].first_series_id, volume);
        assert_eq!(rows[2].identity, FinancialLegendIdentity::Indicator(sma));
    }

    #[test]
    fn a_volume_value_reads_in_its_column_hue_not_the_price_bar_colors() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        chart
            .set_series_data(
                0,
                &[1.0, 2.0],
                &[10.0, 12.0],
                &[12.0, 13.0],
                &[9.0, 10.0],
                &[11.0, 11.0],
            )
            .unwrap();
        chart
            .series_entry_mut(0)
            .unwrap()
            .down_color
            .replace("#ffffff".to_string());
        let volume = chart.add_series(SeriesKind::Histogram);
        chart
            .set_series_data(
                volume,
                &[1.0, 2.0],
                &[100.0, 120.0],
                &[100.0, 120.0],
                &[100.0, 120.0],
                &[100.0, 120.0],
            )
            .unwrap();
        chart.series_entry_mut(volume).unwrap().histogram_updown = true;
        let volume_row = |chart: &ChartEngine, logical_index| {
            chart
                .financial_legend(FinancialLegendRequest {
                    logical_index,
                    primary_title: "BTC",
                    show_primary_ohlc: true,
                    primary_values_series: None,
                    leading_series: &[HostLegendSeries {
                        identity: 7,
                        series_id: volume,
                        title: "Volume",
                        settings_available: false,
                        tone_from_primary: false,
                    }],
                    trailing_series: &[],
                })
                .remove(1)
        };
        let hue = |rgb: (u8, u8, u8)| Some(crate::Color::rgb(rgb.0, rgb.1, rgb.2).to_hex());

        let falling = volume_row(&chart, None);
        assert_eq!(falling.tone, FinancialLegendTone::Neutral);
        assert_eq!(
            falling.values[0].color,
            hue(aeris_charts_core::style::DEFAULT_NEGATIVE_RGB),
            "a falling bar's volume reads in the volume down hue, not the custom candle color"
        );
        let rising = volume_row(&chart, Some(0));
        assert_eq!(
            rising.values[0].color,
            hue(aeris_charts_core::style::DEFAULT_POSITIVE_RGB)
        );

        chart.series_entry_mut(volume).unwrap().histogram_updown = false;
        chart
            .series_entry_mut(volume)
            .unwrap()
            .line_color
            .replace("#123456".to_string());
        assert_eq!(
            volume_row(&chart, None).values[0].color.as_deref(),
            Some("#123456"),
            "a single-color histogram reads in its own color"
        );
    }

    #[test]
    fn a_volume_indicator_reads_its_columns_and_average_in_their_own_colors() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        chart
            .set_series_data(
                0,
                &[1.0, 2.0, 3.0],
                &[10.0, 12.0, 11.0],
                &[12.0, 13.0, 12.0],
                &[9.0, 10.0, 9.0],
                &[11.0, 11.0, 12.0],
            )
            .unwrap();
        let weights = chart.add_series(SeriesKind::Histogram);
        chart
            .set_series_data(
                weights,
                &[1.0, 2.0, 3.0],
                &[100.0, 200.0, 300.0],
                &[100.0, 200.0, 300.0],
                &[100.0, 200.0, 300.0],
                &[100.0, 200.0, 300.0],
            )
            .unwrap();
        let outputs = chart.add_indicator_kind(
            0,
            crate::IndicatorKind::Volume {
                period: 2,
                exponential: true,
            },
            Some(weights),
        );
        let [columns, average] = outputs[..] else {
            panic!("volume has a column and an average output");
        };
        let mut style = chart.indicator_info(columns).unwrap().style;
        style.up_color = Some("#00ff00".into());
        style.down_color = Some("#ff00ff".into());
        assert!(chart.set_indicator_output_style(columns, style));
        let mut average_style = chart.indicator_info(average).unwrap().style;
        average_style.line_color = Some("#123456".into());
        assert!(chart.set_indicator_output_style(average, average_style));
        let volume_row = |chart: &ChartEngine, logical_index| {
            chart
                .financial_legend(FinancialLegendRequest {
                    logical_index,
                    primary_title: "BTC",
                    show_primary_ohlc: true,
                    primary_values_series: None,
                    leading_series: &[],
                    trailing_series: &[],
                })
                .into_iter()
                .find(|row| row.identity == FinancialLegendIdentity::Indicator(columns))
                .expect("volume legend row")
        };

        let falling = volume_row(&chart, Some(1));
        assert_eq!(falling.title, "Volume");
        assert_eq!(falling.values.len(), 2, "columns and average, unlabeled");
        assert_eq!(falling.values[0].color.as_deref(), Some("#ff00ff"));
        assert_eq!(falling.values[1].color.as_deref(), Some("#123456"));
        assert!(
            !falling.values[1].text.starts_with("MA"),
            "volume values read by color alone"
        );
        let rising = volume_row(&chart, Some(2));
        assert_eq!(rising.values[0].color.as_deref(), Some("#00ff00"));
    }

    #[test]
    fn a_reinstalled_volume_indicator_is_titled_after_its_columns() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let times = [1.0, 2.0];
        chart
            .set_series_data(
                0,
                &times,
                &[10.0, 12.0],
                &[12.0, 13.0],
                &[9.0, 10.0],
                &[11.0, 11.0],
            )
            .unwrap();
        let weights = chart.add_series(SeriesKind::Histogram);
        let volume = [100.0, 120.0];
        chart
            .set_series_data(weights, &times, &volume, &volume, &volume, &volume)
            .unwrap();
        let kind = crate::IndicatorKind::Volume {
            period: 20,
            exponential: false,
        };
        let replaced = chart.add_indicator_kind(0, kind.clone(), Some(weights));
        assert!(chart.remove_indicator_binding(replaced[0]));
        let outputs = chart.add_indicator_kind(0, kind, Some(weights));
        let [columns, average] = outputs[..] else {
            panic!("volume has a column and an average output");
        };
        let slot = |id| chart.series_entries().iter().position(|s| s.id == id);
        assert!(
            slot(average) < slot(columns),
            "freed slots are reused last-in first-out, so the average takes the lower slot"
        );
        let mut style = chart.indicator_info(average).unwrap().style;
        style.visible = false;
        assert!(chart.set_indicator_output_style(average, style));

        let row = chart
            .financial_legend(FinancialLegendRequest {
                logical_index: None,
                primary_title: "BTC",
                show_primary_ohlc: true,
                primary_values_series: None,
                leading_series: &[],
                trailing_series: &[],
            })
            .into_iter()
            .find(|row| row.identity == FinancialLegendIdentity::Indicator(columns))
            .expect("volume legend row");
        assert_eq!(row.title, "Volume");
        assert_eq!(row.first_series_id, columns);
        assert_eq!(row.values.len(), 1, "a hidden average adds no value");
    }

    #[test]
    fn host_legend_descriptors_are_bounded() {
        let chart = ChartEngine::new(800.0, 500.0, 1.0);
        let descriptors = (0..32)
            .map(|identity| HostLegendSeries {
                identity,
                series_id: 0,
                title: "Host",
                settings_available: false,
                tone_from_primary: false,
            })
            .collect::<Vec<_>>();
        let rows = chart.financial_legend(FinancialLegendRequest {
            logical_index: None,
            primary_title: "",
            show_primary_ohlc: false,
            primary_values_series: None,
            leading_series: &descriptors,
            trailing_series: &[],
        });
        assert_eq!(rows.len(), 1 + MAX_HOST_LEGEND_SERIES);
    }

    #[test]
    fn a_whitespace_primary_reads_out_its_values_series() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let nan = [f64::NAN; 2];
        chart
            .set_series_data(0, &[60.0, 120.0], &nan, &nan, &nan, &nan)
            .unwrap();
        let footprint = chart
            .add_footprint_series(crate::FootprintSeriesOptions {
                aggregation: crate::FootprintAggregationOptions {
                    tick_size: 1.0,
                    ticks_per_row: 1,
                    ..crate::FootprintAggregationOptions::default()
                },
                visual: crate::FootprintVisualOptions::default(),
            })
            .unwrap();
        chart
            .set_footprint_trades(
                footprint,
                vec![crate::FootprintTrade {
                    timestamp_micros: 120_000_000,
                    price: 100.0,
                    volume: 2.0,
                    aggressor: crate::AggressorSide::Buy,
                    bid: None,
                    ask: None,
                    sequence: None,
                    trade_id: None,
                    conditions: 0,
                    session_id: None,
                }],
            )
            .unwrap();
        let primary_row = |values_series| {
            chart
                .financial_legend(FinancialLegendRequest {
                    logical_index: None,
                    primary_title: "BTC",
                    show_primary_ohlc: true,
                    primary_values_series: values_series,
                    leading_series: &[],
                    trailing_series: &[],
                })
                .remove(0)
        };
        let blank = primary_row(None);
        assert!(blank.values.iter().all(|value| value.text.ends_with("--")));
        let read_out = primary_row(Some(footprint));
        assert_eq!(read_out.identity, FinancialLegendIdentity::Primary);
        assert_eq!(read_out.values[3].text, "C 100");
        assert_eq!(read_out.tone, FinancialLegendTone::Bullish);
    }
}
