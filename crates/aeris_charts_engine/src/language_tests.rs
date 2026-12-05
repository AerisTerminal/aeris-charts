//! Integration coverage for [`ChartLanguage`]: switching the chart language re-titles
//! engine-generated text, localizes legends and drawing schemas, installs the built-in
//! month-name tables, and never touches host-supplied strings.

use crate::{ChartEngine, ChartLanguage, DrawingKind, FinancialLegendRequest};

fn settled_chart() -> ChartEngine {
    let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
    let times = (0..10).map(|i| (i * 3600) as f64).collect::<Vec<_>>();
    let values = [11.0, 12.0, 11.0, 10.0, 11.0, 12.0, 13.0, 12.0, 11.0, 10.0];
    chart
        .set_series_data(0, &times, &values, &values, &values, &values)
        .unwrap();
    chart.time_scale.set_width(800.0);
    chart.fit_content();
    chart.build_frame();
    chart
}

#[test]
fn language_switch_installs_builtin_month_tables_and_repeating_it_is_a_noop() {
    let mut chart = settled_chart();
    assert_eq!(chart.month_names.short[0], "Jan");
    chart.set_language(ChartLanguage::Russian);
    assert_eq!(chart.month_names.short[0], "Янв");
    assert_eq!(chart.month_names.long[0], "Январь");
    let custom: [String; 12] = std::array::from_fn(|index| format!("M{index}"));
    chart.set_month_names(custom.clone(), custom);
    // An unchanged language must not touch a host-installed month table.
    chart.set_language(ChartLanguage::Russian);
    assert_eq!(chart.month_names.short[0], "M0");
    chart.set_language(ChartLanguage::English);
    assert_eq!(chart.month_names.short[0], "Jan");
}

#[test]
fn financial_legend_ohlc_labels_follow_the_language() {
    let mut chart = settled_chart();
    chart.set_language(ChartLanguage::Russian);
    let legend = chart.financial_legend(FinancialLegendRequest {
        logical_index: None,
        primary_title: "BTC",
        show_primary_ohlc: true,
        primary_values_series: None,
        leading_series: &[],
        trailing_series: &[],
    });
    let row = legend
        .iter()
        .find(|row| row.identity == crate::FinancialLegendIdentity::Primary)
        .unwrap();
    let prefixes: Vec<&str> = row
        .values
        .iter()
        .map(|value| value.text.split(' ').next().unwrap())
        .collect();
    assert_eq!(prefixes, ["Откр", "Макс", "Мин", "Закр"]);
}

#[test]
fn drawing_schema_labels_come_in_the_requested_language() {
    let english = crate::drawing_property_schema(DrawingKind::TrendLine, ChartLanguage::English);
    let russian = crate::drawing_property_schema(DrawingKind::TrendLine, ChartLanguage::Russian);
    fn label<'a>(schema: &'a crate::DrawingPropertySchema, name: &str) -> &'a str {
        schema
            .properties
            .iter()
            .find(|property| property.name == name)
            .unwrap()
            .label
            .as_str()
    }
    assert_eq!(label(&english, "color"), "Line");
    assert_eq!(label(&russian, "color"), "Линия");
    assert_eq!(label(&russian, "width"), "Толщина");
    assert_eq!(label(&russian, "visible"), "Видимость");
    // Anchor labels localize; property names stay the persisted identifiers.
    assert_eq!(russian.anchors[0].label, "Точка 1");
    assert_eq!(english.anchors[0].label, "Point 1");
}

#[cfg(feature = "complete")]
#[test]
fn statistics_sample_counts_follow_language_plural_rules() {
    use crate::text::samples_count;
    assert_eq!(samples_count(ChartLanguage::English, 1), "1 sample");
    assert_eq!(samples_count(ChartLanguage::English, 3), "3 samples");
    assert_eq!(samples_count(ChartLanguage::Russian, 21), "21 наблюдение");
    assert_eq!(samples_count(ChartLanguage::Russian, 3), "3 наблюдения");
    assert_eq!(samples_count(ChartLanguage::Russian, 12), "12 наблюдений");
}
