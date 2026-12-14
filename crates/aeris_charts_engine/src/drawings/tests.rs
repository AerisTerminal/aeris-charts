//! Headless tests for the engine-owned drawing objects (drawings.rs): model validation,
//! options JSON, hit-testing, anchor/body drag math, and the interactive creation flow.

use aeris_charts_core::style::DEFAULT_PRIMARY_RGB;
use aeris_charts_render::draw_list::{LineType, Prim};

use super::*;

/// One candle series over 10 hourly bars with a settled layout (dpr 1, pane = the full
/// 800×500 content area) — the same fixture as the series hit-test tests.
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

fn x_at(chart: &ChartEngine, logical: f64) -> f64 {
    chart.logical_to_coordinate(logical).unwrap()
}

fn y_at(chart: &ChartEngine, price: f64) -> f64 {
    chart.series_price_to_coordinate(0, price).unwrap()
}

fn add_trend(chart: &mut ChartEngine) -> DrawingId {
    chart
        .add_drawing(
            DrawingKind::TrendLine,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.5,
                },
                DrawingPoint {
                    logical: 7.0,
                    price: 12.5,
                },
            ],
            None,
        )
        .unwrap()
}

#[test]
fn trend_labels_default_to_top_right_without_changing_standalone_text_defaults() {
    let mut chart = settled_chart();
    let trend = add_trend(&mut chart);
    let trend = chart.drawing(trend).unwrap();
    assert_eq!(trend.text_h_align, DrawingTextHAlign::Right);
    assert_eq!(trend.text_v_align, DrawingTextVAlign::Top);

    let text = chart
        .add_drawing(
            DrawingKind::Text,
            0,
            vec![DrawingPoint {
                logical: 4.0,
                price: 11.0,
            }],
            None,
        )
        .unwrap();
    let text = chart.drawing(text).unwrap();
    assert_eq!(text.text_h_align, DrawingTextHAlign::Center);
    assert_eq!(text.text_v_align, DrawingTextVAlign::Middle);
}

#[test]
fn drawing_history_reverses_create_delete_points_and_style() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    let initial_drawing = chart.drawing(id).unwrap().clone();

    assert!(chart.undo());
    assert!(chart.drawing(id).is_none());
    assert!(chart.redo());
    assert_eq!(chart.drawing(id), Some(&initial_drawing));

    assert!(chart.drawing_apply_options(id, r##"{"color":"#ff0000","width":5}"##));
    let styled = chart.drawing(id).unwrap().clone();
    assert_ne!(styled, initial_drawing);
    assert!(chart.undo());
    assert_eq!(chart.drawing(id), Some(&initial_drawing));
    assert!(chart.redo());
    assert_eq!(chart.drawing(id), Some(&styled));

    let moved_points = vec![
        DrawingPoint {
            logical: 3.0,
            price: 11.0,
        },
        DrawingPoint {
            logical: 8.0,
            price: 13.0,
        },
    ];
    assert!(chart.drawing_set_points(id, &serde_json::to_string(&moved_points).unwrap()));
    assert_eq!(chart.drawing(id).unwrap().points, moved_points);
    assert!(chart.undo());
    assert_eq!(chart.drawing(id), Some(&styled));
    assert!(chart.redo());
    assert_eq!(chart.drawing(id).unwrap().points, moved_points);

    assert!(chart.remove_drawing(id));
    assert!(chart.drawing(id).is_none());
    assert!(chart.undo());
    assert_eq!(chart.drawing(id).unwrap().points, moved_points);
    assert!(chart.redo());
    assert!(chart.drawing(id).is_none());
}

#[test]
fn historical_insert_rebases_fractional_anchors_and_history_without_a_history_command() {
    let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
    let times = [10.0, 20.0, 30.0];
    let values = [10.0, 11.0, 12.0];
    chart
        .set_series_data(0, &times, &values, &values, &values, &values)
        .unwrap();
    let id = chart
        .add_drawing(
            DrawingKind::TrendLine,
            0,
            vec![
                DrawingPoint {
                    logical: 0.5,
                    price: 10.0,
                },
                DrawingPoint {
                    logical: 1.0,
                    price: 11.0,
                },
            ],
            None,
        )
        .unwrap();

    assert!(chart.undo());
    assert!(chart.drawing(id).is_none());
    assert!(chart.update_series_bar(0, 15.0, [10.5; 4]));
    assert!(chart.redo());
    assert_eq!(chart.drawing(id).unwrap().points[0].logical, 1.0);
    assert_eq!(chart.drawing(id).unwrap().points[1].logical, 2.0);
}

#[test]
fn divergent_series_keep_exact_shared_timestamp_anchors() {
    let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
    let divergent = chart.add_series(SeriesKind::Line);
    let primary_times = [10.0, 20.0, 30.0, 40.0];
    let primary_values = [10.0, 11.0, 12.0, 13.0];
    chart
        .set_series_data(
            0,
            &primary_times,
            &primary_values,
            &primary_values,
            &primary_values,
            &primary_values,
        )
        .unwrap();
    chart
        .set_series_data(divergent, &[20.0], &[20.0], &[20.0], &[20.0], &[20.0])
        .unwrap();
    let id = chart
        .add_drawing(
            DrawingKind::TrendLine,
            0,
            vec![
                DrawingPoint {
                    logical: 1.0,
                    price: 11.0,
                },
                DrawingPoint {
                    logical: 3.0,
                    price: 13.0,
                },
            ],
            None,
        )
        .unwrap();

    let replacement_times = [15.0, 30.0, 35.0, 40.0];
    let replacement_values = [10.5, 12.0, 12.5, 13.0];
    chart
        .set_series_data(
            0,
            &replacement_times,
            &replacement_values,
            &replacement_values,
            &replacement_values,
            &replacement_values,
        )
        .unwrap();

    assert_eq!(chart.data.merged_times(), &[15, 20, 30, 35, 40]);
    assert_eq!(chart.drawing(id).unwrap().points[0].logical, 1.0);
    assert_eq!(chart.drawing(id).unwrap().points[1].logical, 4.0);
}

#[test]
fn current_replacement_and_tail_append_do_not_move_drawings() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    let points = chart.drawing(id).unwrap().points.clone();

    assert!(chart.update_series_bar(0, 9.0 * 3_600.0, [10.25; 4]));
    assert_eq!(chart.drawing(id).unwrap().points, points);
    assert!(chart.update_series_bar(0, 10.0 * 3_600.0, [10.5; 4]));
    assert_eq!(chart.drawing(id).unwrap().points, points);
}

#[test]
fn cap_trim_rebases_4096_point_drawing_by_the_exact_129_removed_rows() {
    let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
    let times = (0..4_096).map(|index| index as f64).collect::<Vec<_>>();
    let values = vec![10.0; times.len()];
    chart
        .set_series_data(0, &times, &values, &values, &values, &values)
        .unwrap();
    assert!(chart.set_series_max_points(0, Some(4_096)));
    let id = chart
        .add_drawing(
            DrawingKind::TrendLine,
            0,
            vec![
                DrawingPoint {
                    logical: 128.5,
                    price: 10.0,
                },
                DrawingPoint {
                    logical: 4_095.0,
                    price: 10.0,
                },
            ],
            None,
        )
        .unwrap();

    assert!(chart.update_series_bar(0, 4_096.0, [10.0; 4]));

    assert_eq!(chart.data.merged_times().len(), 3_968);
    assert_eq!(chart.data.merged_times().first(), Some(&129));
    assert_eq!(chart.drawing(id).unwrap().points[0].logical, -0.5);
    assert_eq!(chart.drawing(id).unwrap().points[1].logical, 3_966.0);
}

#[test]
fn active_drawing_state_and_pixel_baselines_rebase_with_the_union() {
    let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
    let times = [10.0, 20.0, 30.0];
    let values = [10.0, 11.0, 12.0];
    chart
        .set_series_data(0, &times, &values, &values, &values, &values)
        .unwrap();
    chart.time_scale.set_width(800.0);
    chart.fit_content();
    chart.build_frame();
    let id = chart
        .add_drawing(
            DrawingKind::TrendLine,
            0,
            vec![
                DrawingPoint {
                    logical: 0.5,
                    price: 10.0,
                },
                DrawingPoint {
                    logical: 1.5,
                    price: 11.0,
                },
            ],
            None,
        )
        .unwrap();
    let drawing = chart.drawing(id).unwrap().clone();
    chart.drawing_drag = Some(DrawingDrag {
        id,
        part: DrawingDragPart::Body,
        start_x: 100.0,
        start_y: 100.0,
        current_x: 100.0,
        current_y: 100.0,
        history_points: drawing.points.clone(),
        history_screen_position: (drawing.screen_x, drawing.screen_y),
        history_bars_pattern: drawing.bars_pattern.clone(),
        start_points: drawing.points.clone(),
        start_px: vec![(f64::NAN, f64::NAN); 2],
        start_icon_size: drawing.icon_size,
        history_icon_size: drawing.icon_size,
        duplicate: false,
    });
    chart.drawing_controller.pending = Some(PendingDrawing {
        drawing: Drawing::new(
            0,
            DrawingKind::TrendLine,
            0,
            vec![DrawingPoint {
                logical: 0.5,
                price: 10.0,
            }],
        ),
        preview: Some(DrawingPoint {
            logical: 1.0,
            price: 11.0,
        }),
        pane_constraint: None,
    });
    chart.drawing_controller.brush = Some(BrushCapture {
        pane_index: 0,
        points: vec![
            DrawingPoint {
                logical: 0.25,
                price: 10.0,
            },
            DrawingPoint {
                logical: 1.25,
                price: 11.0,
            },
        ],
        last_px: (f64::NAN, f64::NAN),
        options: Drawing::new(
            0,
            DrawingKind::Brush,
            0,
            vec![
                DrawingPoint {
                    logical: 0.75,
                    price: 10.0,
                },
                DrawingPoint {
                    logical: 1.75,
                    price: 11.0,
                },
            ],
        ),
    });

    assert!(chart.update_series_bar(0, 15.0, [10.5; 4]));

    assert_eq!(chart.drawing(id).unwrap().points[0].logical, 1.0);
    assert_eq!(
        chart.drawing_drag.as_ref().unwrap().start_points[1].logical,
        2.5
    );
    assert_eq!(
        chart
            .drawing_controller
            .pending
            .as_ref()
            .unwrap()
            .drawing
            .points[0]
            .logical,
        1.0
    );
    assert_eq!(
        chart
            .drawing_controller
            .pending
            .as_ref()
            .unwrap()
            .preview
            .unwrap()
            .logical,
        2.0
    );
    let capture = chart.drawing_controller.brush.as_ref().unwrap();
    assert_eq!(capture.points[0].logical, 0.5);
    assert_eq!(capture.points[1].logical, 2.25);
    assert_eq!(capture.options.points[0].logical, 1.5);
    assert!(capture.last_px.0.is_finite() && capture.last_px.1.is_finite());
    assert!(
        chart
            .drawing_drag
            .as_ref()
            .unwrap()
            .start_px
            .iter()
            .all(|(x, y)| x.is_finite() && y.is_finite())
    );
}

#[test]
fn active_drag_rebases_at_the_latest_pointer_without_a_followup_jump() {
    let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
    let times = [10.0, 20.0, 30.0];
    let values = [10.0, 11.0, 12.0];
    chart
        .set_series_data(0, &times, &values, &values, &values, &values)
        .unwrap();
    chart.time_scale.set_width(800.0);
    chart.fit_content();
    chart.build_frame();
    let id = chart
        .add_drawing(
            DrawingKind::TrendLine,
            0,
            vec![
                DrawingPoint {
                    logical: 0.5,
                    price: 10.25,
                },
                DrawingPoint {
                    logical: 1.5,
                    price: 11.25,
                },
            ],
            None,
        )
        .unwrap();
    chart.set_selected_drawing(Some(id));
    let start = chart.drawing_point_to_coordinate(id, 0).unwrap();
    assert!(chart.drawing_drag_start_at(start.0, start.1));
    let pointer = (start.0 + 40.0, start.1 + 20.0);
    chart.drawing_drag_to(pointer.0, pointer.1, DrawingModifiers::default());

    assert!(chart.update_series_bar(0, 15.0, [100.0; 4]));
    chart.build_frame();
    let rebased = chart.drawing(id).unwrap().points.clone();
    chart.drawing_drag_to(pointer.0, pointer.1, DrawingModifiers::default());
    let unchanged = &chart.drawing(id).unwrap().points;
    assert_eq!(unchanged.len(), rebased.len());
    for (actual, expected) in unchanged.iter().zip(&rebased) {
        assert!((actual.logical - expected.logical).abs() < 1e-12);
        assert!((actual.price - expected.price).abs() < 1e-12);
    }

    chart.drawing_drag_cancel();
    assert_eq!(
        chart.drawing(id).unwrap().points,
        [
            DrawingPoint {
                logical: 1.0,
                price: 10.25,
            },
            DrawingPoint {
                logical: 2.5,
                price: 11.25,
            },
        ]
    );
}

#[test]
fn drawing_drag_is_one_history_entry_and_new_mutation_invalidates_redo() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    let before = chart.drawing(id).unwrap().points.clone();
    let x = (x_at(&chart, before[0].logical) + x_at(&chart, before[1].logical)) / 2.0;
    let y = (y_at(&chart, before[0].price) + y_at(&chart, before[1].price)) / 2.0;
    assert!(chart.drawing_drag_start_at(x, y));
    for step in 1..=50 {
        chart.drawing_drag_to(
            x + f64::from(step),
            y + f64::from(step) / 2.0,
            DrawingModifiers::default(),
        );
    }
    chart.drawing_drag_end();
    let after = chart.drawing(id).unwrap().points.clone();
    assert_ne!(after, before);

    assert!(chart.undo());
    assert_eq!(chart.drawing(id).unwrap().points, before);
    // A second undo removes the creation, proving the 50 move samples coalesced into one entry.
    assert!(chart.undo());
    assert!(chart.drawing(id).is_none());
    assert!(chart.redo());
    assert_eq!(chart.drawing(id).unwrap().points, before);

    assert!(chart.drawing_apply_options(id, r##"{"color":"#00ff00"}"##));
    assert!(!chart.can_redo());
    assert!(!chart.redo());
}

#[test]
fn cancelled_drag_rolls_back_and_keyboard_nudge_uses_history() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    let before = chart.drawing(id).unwrap().points.clone();
    let x = (x_at(&chart, before[0].logical) + x_at(&chart, before[1].logical)) / 2.0;
    let y = (y_at(&chart, before[0].price) + y_at(&chart, before[1].price)) / 2.0;

    assert!(chart.drawing_drag_start_at(x, y));
    chart.drawing_drag_to(x + 40.0, y + 20.0, DrawingModifiers::default());
    assert_ne!(chart.drawing(id).unwrap().points, before);
    chart.drawing_drag_cancel();
    assert_eq!(chart.drawing(id).unwrap().points, before);

    chart.set_selected_drawing(Some(id));
    assert!(chart.nudge_selected_drawing(1.0, 0.0, None));
    assert_ne!(chart.drawing(id).unwrap().points, before);
    assert!(chart.undo());
    assert_eq!(chart.drawing(id).unwrap().points, before);
}

#[test]
fn drawings_step_by_price_ticks_vertically_like_bars_horizontally() {
    let mut chart = settled_chart();
    // A futures-style quarter-point tick makes the vertical steps visible.
    chart
        .set_instrument_metadata(crate::InstrumentMetadata {
            tick_size: Some(0.25),
            ..Default::default()
        })
        .unwrap();
    let on_tick = |price: f64| ((price / 0.25).round() * 0.25 - price).abs() < 1e-9;
    let prices = |chart: &ChartEngine, id: DrawingId| {
        chart
            .drawing(id)
            .unwrap()
            .points
            .iter()
            .map(|point| point.price)
            .collect::<Vec<_>>()
    };

    // Placement lands each anchor's price on the tick under the cursor.
    assert!(chart.drawing_create_begin(DrawingKind::TrendLine, None));
    chart.drawing_create_click(
        x_at(&chart, 2.0),
        y_at(&chart, 10.62),
        DrawingModifiers::default(),
    );
    let id = chart.drawing_create_click(
        x_at(&chart, 7.0),
        y_at(&chart, 12.38),
        DrawingModifiers::default(),
    ) as DrawingId;
    assert_eq!(prices(&chart, id), [10.5, 12.5]);

    // A body drag moves in whole ticks and keeps the slope.
    chart.build_frame();
    let (x, y) = (x_at(&chart, 4.0), y_at(&chart, 10.5 + 2.0 * 0.4));
    assert!(chart.drawing_drag_start_at(x, y));
    chart.drawing_drag_to(
        x,
        y - (y_at(&chart, 10.0) - y_at(&chart, 10.33)),
        DrawingModifiers::default(),
    );
    chart.drawing_drag_end();
    let moved = prices(&chart, id);
    assert!(moved.iter().all(|&price| on_tick(price)), "{moved:?}");
    assert!(
        (moved[1] - moved[0] - 2.0).abs() < 1e-9,
        "the shape holds: {moved:?}"
    );
    assert!(moved[0] > 10.5, "the drag moved it up: {moved:?}");

    // An anchor drag lands on a tick too.
    chart.set_selected_drawing(Some(id));
    let (ax, ay) = (x_at(&chart, 2.0), y_at(&chart, moved[0]));
    assert!(chart.drawing_drag_start_at(ax, ay));
    chart.drawing_drag_to(
        ax,
        y_at(&chart, moved[0] - 0.61),
        DrawingModifiers::default(),
    );
    chart.drawing_drag_end();
    let anchored = prices(&chart, id);
    assert!(
        on_tick(anchored[0]) && (anchored[0] - (moved[0] - 0.5)).abs() < 1e-9,
        "{anchored:?}"
    );

    // A one-pixel keyboard nudge still moves a whole tick (a tick here is several pixels).
    assert!(y_at(&chart, 10.0) - y_at(&chart, 10.25) > 1.0);
    assert!(chart.nudge_selected_drawing(0.0, -1.0, None));
    let nudged = prices(&chart, id);
    assert!(
        (nudged[0] - anchored[0] - 0.25).abs() < 1e-9,
        "{anchored:?} -> {nudged:?}"
    );
}

#[test]
fn vertical_line_grabbed_in_neighboring_slot_follows_pointer() {
    let mut chart = settled_chart();
    chart.time_scale.set_bar_spacing(4.0);
    let id = chart
        .add_drawing(
            DrawingKind::VerticalLine,
            0,
            vec![DrawingPoint {
                logical: 4.0,
                price: 11.0,
            }],
            None,
        )
        .unwrap();
    let grab = x_at(&chart, 4.0) + 3.0;
    assert_eq!(chart.snapped_crosshair_index(grab), 5);
    assert!(chart.drawing_drag_start_at(grab, 250.0));
    chart.drawing_drag_to(x_at(&chart, 7.0), 250.0, DrawingModifiers::default());
    chart.drawing_drag_end();
    assert_eq!(chart.drawing(id).unwrap().points[0].logical, 7.0);
}

#[test]
fn off_center_handle_drag_changes_bars_with_the_crosshair() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    chart.set_selected_drawing(Some(id));
    let (x, y) = chart.drawing_point_to_coordinate(id, 0).unwrap();
    assert!(chart.drawing_drag_start_at(x + 3.0, y));
    for logical in [3.0, 4.0, 3.0, 2.0] {
        let cursor = x_at(&chart, logical) - chart.bar_spacing() / 2.0 + 1.0;
        chart.drawing_drag_to(cursor, y, DrawingModifiers::default());
        assert_eq!(chart.snapped_crosshair_index(cursor) as f64, logical);
        assert_eq!(chart.drawing(id).unwrap().points[0].logical, logical);
    }
    chart.drawing_drag_end();
}

#[test]
fn drawings_move_bar_by_bar_horizontally_and_land_prices_on_the_scale_tick() {
    let mut chart = settled_chart();
    let bar = chart.bar_spacing();

    // Creation lands each anchor on the bar under the cursor; the price stays continuous.
    assert!(chart.drawing_create_begin(DrawingKind::TrendLine, None));
    let (x0, y0) = (x_at(&chart, 2.0) + 0.3 * bar, y_at(&chart, 10.37));
    assert_eq!(
        chart.drawing_create_click(x0, y0, DrawingModifiers::default()),
        -1
    );
    let id = chart.drawing_create_click(
        x_at(&chart, 7.0) - 0.4 * bar,
        y_at(&chart, 12.21),
        DrawingModifiers::default(),
    );
    assert!(id > 0);
    let id = id as DrawingId;
    let created = chart.drawing(id).unwrap().points.clone();
    assert_eq!(
        created
            .iter()
            .map(|point| point.logical)
            .collect::<Vec<_>>(),
        [2.0, 7.0]
    );
    assert!((created[0].price - 10.37).abs() < 1e-9);

    // A body move of 1.4 bars steps exactly one bar and keeps the shape.
    // Grab the line on bar 4's center so the slot under the cursor is unambiguous.
    let x = x_at(&chart, 4.0);
    let y = y_at(
        &chart,
        created[0].price + (created[1].price - created[0].price) * 0.4,
    );
    assert!(chart.drawing_drag_start_at(x, y));
    chart.drawing_drag_to(x + 1.4 * bar, y + 7.0, DrawingModifiers::default());
    chart.drawing_drag_end();
    let moved = chart.drawing(id).unwrap().points.clone();
    assert_eq!(
        moved.iter().map(|point| point.logical).collect::<Vec<_>>(),
        [3.0, 8.0]
    );
    assert!(
        moved[0].price != created[0].price,
        "price follows the cursor"
    );

    // An anchor drag lands on the bar under the moved anchor.
    chart.set_selected_drawing(Some(id));
    let (ax, ay) = (x_at(&chart, 3.0), y_at(&chart, moved[0].price));
    assert!(chart.drawing_drag_start_at(ax, ay));
    chart.drawing_drag_to(ax - 0.7 * bar, ay, DrawingModifiers::default());
    chart.drawing_drag_end();
    assert_eq!(chart.drawing(id).unwrap().points[0].logical, 2.0);

    // A horizontal keyboard nudge moves one whole bar.
    assert!(chart.nudge_selected_drawing(1.0, 0.0, None));
    assert_eq!(
        chart
            .drawing(id)
            .unwrap()
            .points
            .iter()
            .map(|point| point.logical)
            .collect::<Vec<_>>(),
        [3.0, 9.0]
    );
}

#[test]
fn line_tools_default_to_two_pixels_freehand_wider_and_other_tools_to_one() {
    for spec in crate::drawings::tools::DRAWING_TOOL_SPECS {
        let expected = match spec.kind {
            DrawingKind::TrendLine
            | DrawingKind::HorizontalLine
            | DrawingKind::HorizontalRay
            | DrawingKind::VerticalLine
            | DrawingKind::Ray
            | DrawingKind::ExtendedLine
            | DrawingKind::InfoLine
            | DrawingKind::TrendAngle
            | DrawingKind::CrossLine
            | DrawingKind::ArrowLine => 2.0,
            DrawingKind::Brush => 4.0,
            DrawingKind::Highlighter => 22.0,
            _ => 1.0,
        };
        assert_eq!(spec.default_width, expected, "{}", spec.name);
    }
}

#[test]
fn fibonacci_tools_default_to_dashed_strokes_and_levels_and_others_to_solid() {
    let mut chart = settled_chart();
    let mut fibonacci_tools = 0;
    for spec in crate::drawings::tools::DRAWING_TOOL_SPECS {
        let expected = if spec.name.starts_with("fibonacci_") {
            fibonacci_tools += 1;
            LineStyle::Dashed
        } else {
            LineStyle::Solid
        };
        assert_eq!(spec.default_style, expected, "{}", spec.name);
        let drawing = crate::drawings::Drawing::new(1, spec.kind, 0, Vec::new());
        assert_eq!(drawing.style, expected, "{}", spec.name);
        let level_style = if expected == LineStyle::Dashed {
            "dashed"
        } else {
            "solid"
        };
        assert!(
            drawing
                .levels
                .iter()
                .all(|level| level.style == level_style),
            "{}",
            spec.name
        );
    }
    assert_eq!(fibonacci_tools, 10);

    // A host-supplied style at creation wins over the tool default.
    let id = chart
        .add_drawing(
            DrawingKind::FibonacciRetracement,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.0,
                },
                DrawingPoint {
                    logical: 6.0,
                    price: 12.0,
                },
            ],
            Some(r#"{"style":"solid"}"#),
        )
        .unwrap();
    let drawing = chart.drawing(id).unwrap();
    assert_eq!(drawing.style, LineStyle::Solid);
    assert!(drawing.levels.iter().all(|level| level.style == "solid"));
}

#[test]
fn touch_profile_expands_anchor_hits_without_changing_precision_hits() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    chart.set_selected_drawing(Some(id));
    let point = chart.drawing(id).unwrap().points[0];
    let x = x_at(&chart, point.logical) + 15.0;
    let y = y_at(&chart, point.price) + 15.0;
    assert!(
        chart
            .hit_test_drawing_with_profile(x, y, HitProfile::PRECISION)
            .is_none()
    );
    let touch = chart
        .hit_test_drawing_with_profile(x, y, HitProfile::TOUCH)
        .expect("44px touch anchor target");
    assert_eq!(touch.id, id);
    assert_eq!(touch.part, DrawingDragPart::Anchor(0));
}

#[test]
fn drawing_history_is_bounded_to_one_hundred_operations() {
    let mut chart = settled_chart();
    for offset in 0..101 {
        chart
            .add_drawing(
                DrawingKind::HorizontalLine,
                0,
                vec![DrawingPoint {
                    logical: f64::from(offset),
                    price: 10.0,
                }],
                None,
            )
            .unwrap();
    }
    let mut undone = 0;
    while chart.undo() {
        undone += 1;
    }
    assert_eq!(undone, 100);
    assert_eq!(chart.drawings().len(), 1);
}

#[test]
fn delete_undo_restores_prior_drawing_order() {
    let mut chart = settled_chart();
    let ids = (0..3)
        .map(|offset| {
            chart
                .add_drawing(
                    DrawingKind::HorizontalLine,
                    0,
                    vec![DrawingPoint {
                        logical: f64::from(offset),
                        price: 10.0 + f64::from(offset),
                    }],
                    None,
                )
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert!(chart.remove_drawing(ids[1]));
    assert!(chart.undo());
    assert_eq!(
        chart
            .drawings()
            .iter()
            .map(|drawing| drawing.id)
            .collect::<Vec<_>>(),
        ids
    );
}

#[test]
fn add_drawing_validates_inputs() {
    let mut chart = settled_chart();
    // Wrong anchor counts are rejected.
    assert!(
        chart
            .add_drawing(
                DrawingKind::TrendLine,
                0,
                vec![DrawingPoint {
                    logical: 1.0,
                    price: 11.0
                }],
                None,
            )
            .is_none()
    );
    assert!(
        chart
            .add_drawing(
                DrawingKind::HorizontalLine,
                0,
                vec![
                    DrawingPoint {
                        logical: 1.0,
                        price: 11.0
                    },
                    DrawingPoint {
                        logical: 2.0,
                        price: 12.0
                    },
                ],
                None,
            )
            .is_none()
    );
    // A stale pane index is rejected.
    assert!(
        chart
            .add_drawing(
                DrawingKind::Text,
                7,
                vec![DrawingPoint {
                    logical: 1.0,
                    price: 11.0
                }],
                None,
            )
            .is_none()
    );
    // Non-finite anchors are rejected.
    assert!(
        chart
            .add_drawing(
                DrawingKind::Text,
                0,
                vec![DrawingPoint {
                    logical: f64::NAN,
                    price: 11.0
                }],
                None,
            )
            .is_none()
    );
    assert!(
        chart
            .add_drawing(
                DrawingKind::Path,
                0,
                vec![
                    DrawingPoint {
                        logical: 1.0,
                        price: 11.0,
                    };
                    MAX_DRAWING_POINTS + 1
                ],
                None,
            )
            .is_none()
    );
    assert_eq!(chart.drawings().len(), 0);
}

#[test]
fn options_patch_merges_and_serializes() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    assert!(chart.drawing_apply_options(
        id,
        r#"{"color":"rgb(200, 50, 100)","width":4,"style":"dashed","text":"hi",
            "text_h_align":"left","text_v_align":"top","text_bold":true,"text_size":18}"#,
    ));
    let options: serde_json::Value =
        serde_json::from_str(&chart.drawing_options_json(id).unwrap()).unwrap();
    assert_eq!(options["color"], "rgb(200, 50, 100)");
    assert_eq!(options["width"], 4.0);
    assert_eq!(options["style"], "dashed");
    assert_eq!(options["text"], "hi");
    assert_eq!(options["text_h_align"], "left");
    assert_eq!(options["text_v_align"], "top");
    assert_eq!(options["text_bold"], true);
    assert_eq!(options["text_size"], 18.0);
    // Malformed JSON and unknown ids are host no-ops.
    assert!(!chart.drawing_apply_options(id, "{nope"));
    assert!(!chart.drawing_apply_options(999, "{}"));
    // Absent keys keep their values (reference merge semantics).
    assert!(chart.drawing_apply_options(id, r#"{"text":"bye"}"#));
    let options: serde_json::Value =
        serde_json::from_str(&chart.drawing_options_json(id).unwrap()).unwrap();
    assert_eq!(options["text"], "bye");
    assert_eq!(options["width"], 4.0);
}

#[test]
fn b2_typed_schema_state_visibility_and_locked_contract() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    let schema: serde_json::Value =
        serde_json::from_str(&chart.drawing_property_schema_json(id).unwrap()).unwrap();
    assert_eq!(schema["revision"], crate::DRAWING_CONTRACT_REVISION);
    assert!(
        schema["properties"]
            .as_array()
            .unwrap()
            .iter()
            .any(|property| property["name"] == "locked")
    );
    let kind_options: serde_json::Value =
        serde_json::from_str(&chart.drawing_kind_options_json(id).unwrap()).unwrap();
    assert_eq!(kind_options["kind"], "generic");
    assert!(chart.drawing_apply_options(
        id,
        r#"{"name":"risk","group_id":"orders","locked":true,"visible":false,"stroke_end":"arrow"}"#,
    ));
    assert!(!chart.drawing_is_visible(id));
    assert!(chart.set_drawing_visibility(id, true));
    assert!(chart.set_drawing_locked(id, true));
    let (x, y) = chart.drawing_point_to_coordinate(id, 0).unwrap();
    assert!(!chart.drawing_drag_start_at(x, y));
    assert_eq!(chart.drawing(id).unwrap().name, "risk");
    assert_eq!(
        chart.drawing(id).unwrap().group_id.as_deref(),
        Some("orders")
    );
    let before = chart.drawing_options_json(id).unwrap();
    assert!(!chart.drawing_apply_options(
        id,
        &format!(
            r#"{{"name":"{}"}}"#,
            "x".repeat(crate::MAX_DRAWING_NAME_BYTES + 1)
        ),
    ));
    assert_eq!(chart.drawing_options_json(id).unwrap(), before);
}

#[test]
fn b2_clipboard_clone_and_z_order_are_bounded_and_undoable() {
    let mut chart = settled_chart();
    let first = add_trend(&mut chart);
    let second = chart
        .add_drawing(
            DrawingKind::HorizontalLine,
            0,
            vec![DrawingPoint {
                logical: 4.0,
                price: 11.0,
            }],
            None,
        )
        .unwrap();
    let payload = chart.copy_drawings_json(&[first]).unwrap();
    let pasted = chart.paste_drawings_json(&payload, 0, 1.0, 0.5).unwrap();
    assert_eq!(pasted.len(), 1);
    assert_ne!(pasted[0], first);
    assert!(chart.move_drawing_z_order(second, -1));
    assert!(chart.undo());
    assert!(chart.drawing(second).is_some());
}

#[test]
fn set_points_validates_count_and_finiteness() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    assert!(chart.drawing_set_points(
        id,
        r#"[{"logical":1.0,"price":10.0},{"logical":8.0,"price":13.0}]"#,
    ));
    let points: serde_json::Value =
        serde_json::from_str(&chart.drawing_points_json(id).unwrap()).unwrap();
    assert_eq!(points[1]["logical"], 8.0);
    assert!(!chart.drawing_set_points(id, r#"[{"logical":1.0,"price":10.0}]"#));
    assert!(!chart.drawing_set_points(id, "[1,2]"));
    assert!(!chart.drawing_set_points(999, "[]"));
}

#[test]
fn trend_line_body_hit_and_miss() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    let (x1, y1) = (x_at(&chart, 2.0), y_at(&chart, 10.5));
    let (x2, y2) = (x_at(&chart, 7.0), y_at(&chart, 12.5));
    let (mx, my) = ((x1 + x2) / 2.0, (y1 + y2) / 2.0);
    let hit = chart.hit_test_drawing(mx, my).unwrap();
    assert_eq!(hit.id, id);
    assert_eq!(hit.part, DrawingDragPart::Body);
    assert_eq!(hit.cursor, "pointer");
    // Within tolerance of the stroke (width 2 -> 1 + 3 px).
    assert!(chart.hit_test_drawing(mx, my + 3.5).is_some());
    // A clear miss far off the segment.
    assert!(chart.hit_test_drawing(mx, my + 12.0).is_none());
    // Past the segment's end (no extension beyond the anchors).
    assert!(chart.hit_test_drawing(x2 + 40.0, y2 - 20.0).is_none());
}

#[test]
fn horizontal_line_and_ray_hits() {
    let mut chart = settled_chart();
    let line = chart
        .add_drawing(
            DrawingKind::HorizontalLine,
            0,
            vec![DrawingPoint {
                logical: 3.0,
                price: 11.0,
            }],
            None,
        )
        .unwrap();
    let ray = chart
        .add_drawing(
            DrawingKind::HorizontalRay,
            0,
            vec![DrawingPoint {
                logical: 6.0,
                price: 12.0,
            }],
            None,
        )
        .unwrap();
    let (line_y, ray_y) = (y_at(&chart, 11.0), y_at(&chart, 12.0));
    // The full-width line hits at any x.
    assert_eq!(chart.hit_test_drawing(10.0, line_y).unwrap().id, line);
    assert_eq!(chart.hit_test_drawing(790.0, line_y).unwrap().id, line);
    // The ray hits only right of its anchor (it is topmost, so it wins near its level).
    let anchor_x = x_at(&chart, 6.0);
    assert_eq!(
        chart.hit_test_drawing(anchor_x + 30.0, ray_y).unwrap().id,
        ray
    );
    assert!(chart.hit_test_drawing(anchor_x - 30.0, ray_y).is_none());

    // A right ray whose origin is already beyond the right pane edge has no visible body. The
    // resolved geometry must retain that direction instead of normalizing it into a backwards
    // finite segment at the pane edge.
    let offscreen_ray = chart
        .add_drawing(
            DrawingKind::HorizontalRay,
            0,
            vec![DrawingPoint {
                logical: 10_000.0,
                price: 13.0,
            }],
            None,
        )
        .unwrap();
    let offscreen_px = chart
        .drawing_px(chart.drawing(offscreen_ray).unwrap())
        .unwrap()[0]
        .0;
    assert!(offscreen_px > chart.pane_w);
    assert!(
        chart
            .hit_test_drawing(chart.pane_w - 1.0, y_at(&chart, 13.0))
            .is_none()
    );
}

#[test]
fn vertical_line_hit() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::VerticalLine,
            0,
            vec![DrawingPoint {
                logical: 4.0,
                price: 0.0,
            }],
            None,
        )
        .unwrap();
    let x = x_at(&chart, 4.0);
    assert_eq!(chart.hit_test_drawing(x, 60.0).unwrap().id, id);
    assert_eq!(chart.hit_test_drawing(x, 440.0).unwrap().id, id);
    assert!(chart.hit_test_drawing(x + 8.0, 60.0).is_none());
}

#[test]
fn body_drag_with_ctrl_magnets_single_anchor_lines() {
    let mut chart = settled_chart();
    let magnet = DrawingModifiers {
        magnet: true,
        straighten: false,
    };
    // A vertical line dragged by its body with Ctrl snaps its x to the nearest bar center.
    let vline = chart
        .add_drawing(
            DrawingKind::VerticalLine,
            0,
            vec![DrawingPoint {
                logical: 2.3,
                price: 0.0,
            }],
            None,
        )
        .unwrap();
    chart.set_selected_drawing(Some(vline));
    let x = chart.time_scale.logical_to_coordinate(2.3);
    assert!(chart.drawing_drag_start_at(x, 250.0));
    chart.drawing_drag_to(chart.time_scale.logical_to_coordinate(5.4), 250.0, magnet);
    chart.drawing_drag_end();
    let d = chart.drawings.iter().find(|d| d.id == vline).unwrap();
    assert_eq!(d.points[0].logical, 5.0, "snapped to bar 5's center");

    // A horizontal line's body drag with Ctrl snaps its price to the nearest OHLC of the bar
    // under the cursor.
    let hline = chart
        .add_drawing(
            DrawingKind::HorizontalLine,
            0,
            vec![DrawingPoint {
                logical: 2.0,
                price: 10.9,
            }],
            None,
        )
        .unwrap();
    chart.set_selected_drawing(Some(hline));
    let y = y_at(&chart, 10.9);
    assert!(chart.drawing_drag_start_at(x_at(&chart, 4.0), y));
    chart.drawing_drag_to(x_at(&chart, 4.0), y_at(&chart, 11.9), magnet);
    chart.drawing_drag_end();
    let d = chart.drawings.iter().find(|d| d.id == hline).unwrap();
    // Bar 4's OHLC all read 11.0 in the settled fixture — the only snap target.
    assert_eq!(d.points[0].price, 11.0, "snapped to the bar's value");
}

#[test]
fn the_creation_preview_shows_all_eight_rectangle_anchors() {
    let mut chart = settled_chart();
    assert!(chart.drawing_create_begin(DrawingKind::Rectangle, None));
    // First corner committed; the preview follows the cursor — all eight handles paint
    // immediately (the public reference), not only after the second click commits.
    // First corner committed (the -1 "awaiting more anchors" result), the preview follows the
    // cursor — all eight handles paint immediately (the public reference), not only after the commit.
    chart.drawing_create_click(
        x_at(&chart, 2.0),
        y_at(&chart, 10.0),
        DrawingModifiers::default(),
    );
    chart.drawing_create_move(
        x_at(&chart, 6.0),
        y_at(&chart, 12.0),
        DrawingModifiers::default(),
    );
    let handles = painted_handles(&chart.build_frame());
    let squares = handles.iter().filter(|handle| handle.2).count();
    assert_eq!(
        handles.len() - squares,
        4,
        "four round corners during the preview"
    );
    assert_eq!(squares, 4, "four square midpoints during the preview");
    chart.drawing_create_cancel();
}

#[test]
fn a_selected_rectangle_paints_eight_handles_and_a_styleable_border() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::Rectangle,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.0,
                },
                DrawingPoint {
                    logical: 6.0,
                    price: 12.0,
                },
            ],
            None,
        )
        .unwrap();
    chart.set_selected_drawing(Some(id));

    let frame = chart.build_frame();
    let main = &frame.panes[0].main;
    let drawing_color = Color::parse_css(DRAWING_DEFAULT_COLOR).unwrap();
    let handles = painted_handles(&frame);
    let squares = handles.iter().filter(|handle| handle.2).count();
    assert_eq!(
        handles.len() - squares,
        4,
        "four round corners: {handles:?}"
    );
    assert_eq!(squares, 4, "four square midpoints: {handles:?}");
    assert!(!chart.drawing(id).unwrap().border_visible);
    assert!(
        !main
            .iter()
            .any(|p| matches!(p, Prim::RectFrame { color, .. } if *color == drawing_color)),
        "the default rectangle has no border"
    );

    // Dotted/dashed borders: the frame becomes four crisp line prims in the drawing color.
    assert!(chart.drawing_apply_options(id, r#"{"style":"dotted","border_visible":true}"#));
    let frame = chart.build_frame();
    let main = &frame.panes[0].main;
    assert!(
        !main
            .iter()
            .any(|p| matches!(p, Prim::RectFrame { color, .. } if *color == drawing_color)),
        "no solid frame under a dotted border"
    );
    let dotted_lines = main
        .iter()
        .filter(|p| {
            matches!(
                p,
                Prim::HLine { style: LineStyle::Dotted, color, .. }
                | Prim::VLine { style: LineStyle::Dotted, color, .. }
                if *color == drawing_color
            )
        })
        .count();
    assert_eq!(dotted_lines, 4, "four dotted border segments");
}

#[test]
fn a_fixed_range_profile_box_fits_the_traded_range_until_an_edge_pins_it() {
    let mut chart = settled_chart();
    let volume = chart.add_series(SeriesKind::Histogram);
    let times = (0..10).map(|i| (i * 3600) as f64).collect::<Vec<_>>();
    let volumes = [1.0; 10];
    chart
        .set_series_data(volume, &times, &volumes, &volumes, &volumes, &volumes)
        .unwrap();
    assert!(chart.set_series_volume_source(0, Some(volume)));
    // Drawn with a loose box: the profile still covers every traded price of bars 1..=8.
    let id = chart
        .add_drawing(
            DrawingKind::FixedRangeVolumeProfile,
            0,
            vec![
                DrawingPoint {
                    logical: 1.0,
                    price: 11.5,
                },
                DrawingPoint {
                    logical: 8.0,
                    price: 11.2,
                },
            ],
            None,
        )
        .unwrap();
    let profiled = |chart: &ChartEngine| {
        let Ok(crate::ProfileDrawingSnapshot::Volume(profile)) = chart.profile_drawing_snapshot(id)
        else {
            panic!("volume snapshot");
        };
        profile.rows.iter().map(|row| row.total_volume).sum::<f64>()
    };
    assert!((profiled(&chart) - 8.0).abs() < 1e-9);
    chart.build_frame();
    let drawing = chart.drawing(id).unwrap();
    assert!(drawing.profile_fit_prices);
    let (top, bottom) = (drawing.points[0].price, drawing.points[1].price);
    assert!(
        top >= 13.0 && bottom <= 10.0,
        "box snapped to {bottom}..{top}"
    );
    assert!((drawing.points[0].logical - 1.0).abs() < 1e-9);

    chart.set_selected_drawing(Some(id));
    let frame = chart.build_frame();
    let handles = painted_handles(&frame);
    let squares = handles.iter().filter(|handle| handle.2).count();
    assert_eq!(
        handles.len() - squares,
        4,
        "four round corners: {handles:?}"
    );
    assert_eq!(squares, 4, "four square midpoints: {handles:?}");

    // Moving the right edge left re-fits the box to the shorter range (bars 1..=4 top out at 12).
    let mid_y = (y_at(&chart, top) + y_at(&chart, bottom)) / 2.0;
    assert!(chart.drawing_drag_start_at(x_at(&chart, 8.0), mid_y));
    chart.drawing_drag_to(x_at(&chart, 4.0), mid_y, DrawingModifiers::default());
    chart.drawing_drag_end();
    chart.build_frame();
    let drawing = chart.drawing(id).unwrap();
    assert!(drawing.profile_fit_prices);
    assert!(drawing.points[0].price < 13.0, "{:?}", drawing.points);

    // Pulling the top edge below the 12 bar pins the box and drops that volume.
    let high = drawing.points[0].price;
    let mx = (x_at(&chart, 1.0) + x_at(&chart, 4.0)) / 2.0;
    assert!(chart.drawing_drag_start_at(mx, y_at(&chart, high)));
    chart.drawing_drag_to(mx, y_at(&chart, 11.5), DrawingModifiers::default());
    chart.drawing_drag_end();
    chart.build_frame();
    assert!(!chart.drawing(id).unwrap().profile_fit_prices);
    assert!(
        (profiled(&chart) - 3.0).abs() < 1e-9,
        "{}",
        profiled(&chart)
    );
    assert!(chart.drawing(id).unwrap().points[0].price < 12.0);

    // Unselected, the box's right edge grabs it and the open chart beside it does not.
    chart.set_selected_drawing(None);
    let right = x_at(&chart, 4.0);
    let inside_y = y_at(&chart, 10.8);
    assert_eq!(
        chart.hit_test_drawing(right, inside_y).map(|hit| hit.id),
        Some(id)
    );
    assert!(chart.hit_test_drawing(right + 20.0, inside_y).is_none());
}

#[test]
fn rectangle_border_default_and_explicit_override_survive_persistence() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::Rectangle,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.0,
                },
                DrawingPoint {
                    logical: 6.0,
                    price: 12.0,
                },
            ],
            None,
        )
        .unwrap();
    let saved = chart.export_state_json().unwrap();
    assert!(saved.contains("\"border_visible\":false"));
    let mut restored = settled_chart();
    restored.import_state_json(&saved).unwrap();
    assert!(!restored.drawing(id).unwrap().border_visible);

    assert!(chart.drawing_apply_options(id, r#"{"border_visible":true}"#));
    let saved = chart.export_state_json().unwrap();
    assert!(saved.contains("\"border_visible\":true"));
    let mut restored = settled_chart();
    restored.import_state_json(&saved).unwrap();
    assert!(restored.drawing(id).unwrap().border_visible);

    let mut legacy: serde_json::Value = serde_json::from_str(&saved).unwrap();
    legacy["drawings"][0]["style"]
        .as_object_mut()
        .unwrap()
        .remove("border_visible");
    let mut restored = settled_chart();
    restored.import_state_json(&legacy.to_string()).unwrap();
    assert!(restored.drawing(id).unwrap().border_visible);
}

#[test]
fn rectangle_body_hits_the_frame_band_not_the_middle() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::Rectangle,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.0,
                },
                DrawingPoint {
                    logical: 6.0,
                    price: 12.0,
                },
            ],
            None,
        )
        .unwrap();
    let (left, right) = (x_at(&chart, 2.0), x_at(&chart, 6.0));
    let (bottom, top) = (y_at(&chart, 10.0), y_at(&chart, 12.0));
    // the public reference: the fill is not a drag surface while UNSELECTED — the middle misses (the
    // chart pans there); once selected (a border click), the middle moves the drawing.
    assert!(
        chart
            .hit_test_drawing((left + right) / 2.0, (top + bottom) / 2.0)
            .is_none()
    );
    chart.set_selected_drawing(Some(id));
    let mid = chart.hit_test_drawing((left + right) / 2.0, (top + bottom) / 2.0);
    assert_eq!(
        mid,
        Some(DrawingHit {
            id,
            part: DrawingDragPart::Body,
            cursor: "pointer"
        })
    );
    chart.set_selected_drawing(None);
    // The border frame and just outside it (within tolerance) grab the body.
    assert_eq!(chart.hit_test_drawing(left, top).unwrap().id, id);
    assert_eq!(chart.hit_test_drawing(right, bottom).unwrap().id, id);
    assert_eq!(
        chart
            .hit_test_drawing(left, (top + bottom) / 2.0)
            .unwrap()
            .id,
        id
    );
    assert_eq!(
        chart
            .hit_test_drawing((left + right) / 2.0, bottom)
            .unwrap()
            .id,
        id
    );
    assert!(chart.hit_test_drawing(left - 2.0, top).is_some());
    // Clear misses outside the box.
    assert!(chart.hit_test_drawing(left - 12.0, top).is_none());
    assert!(chart.hit_test_drawing(right + 12.0, bottom).is_none());
}

fn add_middle_line_rectangle(chart: &mut ChartEngine) -> DrawingId {
    chart
        .add_drawing(
            DrawingKind::Rectangle,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.0,
                },
                DrawingPoint {
                    logical: 6.0,
                    price: 12.0,
                },
            ],
            None,
        )
        .unwrap()
}

/// `(y, x0, x1, width, style, color)` of every horizontal line prim in the main pane inside
/// the rectangle's horizontal span (the series price line runs elsewhere).
fn main_hlines(chart: &mut ChartEngine) -> Vec<(i32, i32, i32, i32, LineStyle, Color)> {
    let (left, right) = (
        x_at(chart, 2.0).floor() - 1.0,
        x_at(chart, 6.0).ceil() + 2.0,
    );
    let frame = chart.build_frame();
    frame.panes[0]
        .main
        .iter()
        .filter_map(|prim| match prim {
            Prim::HLine {
                y,
                x0,
                x1,
                width,
                style,
                color,
            } if f64::from(*x0) >= left && f64::from(*x1) <= right => {
                Some((*y, *x0, *x1, *width, *style, *color))
            }
            _ => None,
        })
        .collect()
}

fn main_rect_frame(chart: &mut ChartEngine) -> aeris_charts_render::draw_list::IRect {
    let frame = chart.build_frame();
    frame.panes[0]
        .main
        .iter()
        .find_map(|prim| match prim {
            Prim::RectFrame { rect, .. } => Some(*rect),
            _ => None,
        })
        .expect("solid rectangle border")
}

#[test]
fn rectangle_middle_line_is_off_by_default_and_follows_the_border_when_enabled() {
    let mut chart = settled_chart();
    let id = add_middle_line_rectangle(&mut chart);
    let drawing = chart.drawing(id).unwrap();
    assert!(!drawing.middle_line_visible);
    assert_eq!(drawing.middle_line_color, None);
    assert_eq!(drawing.middle_line_width, drawing.width);
    assert_eq!(drawing.middle_line_style, LineStyle::Dashed);
    let options = drawing.options_json();
    assert_eq!(options["middle_line_visible"], false);
    assert_eq!(options["middle_line_color"], "");
    assert_eq!(options["middle_line_width"], 1.0);
    assert_eq!(options["middle_line_style"], "dashed");
    assert!(
        main_hlines(&mut chart).is_empty(),
        "no middle line by default"
    );

    let drawing_color = Color::parse_css(DRAWING_DEFAULT_COLOR).unwrap();
    assert!(
        chart.drawing_apply_options(id, r#"{"middle_line_visible":true,"border_visible":true}"#)
    );
    let rect = main_rect_frame(&mut chart);
    assert_eq!(
        main_hlines(&mut chart),
        [(
            rect.y + (rect.h - 1) / 2,
            rect.x,
            rect.x + rect.w,
            1,
            LineStyle::Dashed,
            drawing_color
        )],
        "a dashed border-colored line through the vertical center, edge to edge"
    );

    // The middle line follows the border color until it gets its own.
    assert!(chart.drawing_apply_options(id, r##"{"color":"#00ff00"}"##));
    assert_eq!(main_hlines(&mut chart)[0].5, Color::rgb(0, 0xff, 0));
    assert!(chart.drawing_apply_options(
        id,
        r##"{"middle_line_color":"#ff0000","middle_line_width":3,"middle_line_style":"dotted"}"##
    ));
    let lines = main_hlines(&mut chart);
    assert_eq!(lines.len(), 1);
    assert_eq!(
        (lines[0].3, lines[0].4, lines[0].5),
        (3, LineStyle::Dotted, Color::rgb(0xff, 0, 0))
    );
    // Unlike the border, the middle line paints without the border.
    assert!(chart.drawing_apply_options(id, r#"{"border_visible":false,"middle_line_color":""}"#));
    let lines = main_hlines(&mut chart);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].5, Color::rgb(0, 0xff, 0));

    let kind_options: serde_json::Value =
        serde_json::from_str(&chart.drawing_kind_options_json(id).unwrap()).unwrap();
    assert_eq!(kind_options["kind"], "rectangle");
    assert_eq!(kind_options["middle_line_visible"], true);
    assert_eq!(kind_options["middle_line_width"], 3.0);
    assert_eq!(kind_options["middle_line_style"], "dotted");
    let schema =
        crate::drawing_property_schema(DrawingKind::Rectangle, crate::ChartLanguage::English);
    for name in [
        "middle_line_visible",
        "middle_line_color",
        "middle_line_width",
        "middle_line_style",
    ] {
        assert!(
            schema
                .properties
                .iter()
                .any(|property| property.name == name),
            "{name}"
        );
    }
}

#[test]
fn rectangle_middle_line_opens_around_middle_aligned_text_only() {
    let mut chart = settled_chart();
    let id = add_middle_line_rectangle(&mut chart);
    assert!(chart.drawing_apply_options(
        id,
        r#"{"middle_line_visible":true,"border_visible":true,"text":"Mid","text_size":12,"text_h_align":"center"}"#
    ));
    let rect = main_rect_frame(&mut chart);
    let frame = chart.build_frame();
    let (text_x, text_y, size) = frame.panes[0]
        .main
        .iter()
        .find_map(|prim| match prim {
            Prim::Text {
                x, y, text, size, ..
            } if text == "Mid" => Some((f64::from(*x), f64::from(*y), f64::from(*size))),
            _ => None,
        })
        .expect("rectangle label");
    let lines = main_hlines(&mut chart);
    assert_eq!(
        lines.len(),
        2,
        "the centered label splits the middle line: {lines:?}"
    );
    let middle_y = rect.y + (rect.h - 1) / 2;
    assert!((text_y - f64::from(middle_y)).abs() <= 1.0);
    // Headless fallback measure: 0.6 em per glyph, centered on the anchor.
    let half_width = 3.0 * size * 0.6 / 2.0;
    let (left, right) = (lines[0], lines[1]);
    assert_eq!((left.0, right.0), (middle_y, middle_y));
    assert_eq!(left.1, rect.x);
    assert_eq!(right.2, rect.x + rect.w);
    assert!(
        f64::from(left.2) <= text_x - half_width,
        "{left:?} {text_x}"
    );
    assert!(
        f64::from(right.1) >= text_x + half_width,
        "{right:?} {text_x}"
    );

    for align in ["top", "bottom"] {
        assert!(chart.drawing_apply_options(id, &format!(r#"{{"text_v_align":"{align}"}}"#)));
        let lines = main_hlines(&mut chart);
        assert_eq!(lines.len(), 1, "{align} text leaves the middle line whole");
        assert_eq!((lines[0].1, lines[0].2), (rect.x, rect.x + rect.w));
    }
}

#[test]
fn rectangle_middle_line_survives_persistence_and_legacy_saves_load_without_it() {
    let mut chart = settled_chart();
    let id = add_middle_line_rectangle(&mut chart);
    let saved = chart.export_state_json().unwrap();
    assert!(
        !saved.contains("middle_line"),
        "defaults are not serialized"
    );

    assert!(chart.drawing_apply_options(
        id,
        r##"{"middle_line_visible":true,"middle_line_color":"#123456","middle_line_width":2,"middle_line_style":"solid"}"##
    ));
    let saved = chart.export_state_json().unwrap();
    let mut restored = settled_chart();
    restored.import_state_json(&saved).unwrap();
    let drawing = restored.drawing(id).unwrap();
    assert!(drawing.middle_line_visible);
    assert_eq!(drawing.middle_line_color.as_deref(), Some("#123456"));
    assert_eq!(drawing.middle_line_width, 2.0);
    assert_eq!(drawing.middle_line_style, LineStyle::Solid);

    let mut legacy: serde_json::Value = serde_json::from_str(&saved).unwrap();
    let style = legacy["drawings"][0]["style"].as_object_mut().unwrap();
    for key in [
        "middle_line_visible",
        "middle_line_color",
        "middle_line_width",
        "middle_line_style",
    ] {
        assert!(style.remove(key).is_some(), "{key}");
    }
    let mut restored = settled_chart();
    restored.import_state_json(&legacy.to_string()).unwrap();
    let drawing = restored.drawing(id).unwrap();
    assert!(!drawing.middle_line_visible);
    assert_eq!(drawing.middle_line_color, None);
    assert_eq!(drawing.middle_line_width, 1.0);
    assert_eq!(drawing.middle_line_style, LineStyle::Dashed);
}

#[test]
fn a_visible_rectangle_middle_line_is_a_hit_band() {
    let mut chart = settled_chart();
    let id = add_middle_line_rectangle(&mut chart);
    let (left, right) = (x_at(&chart, 2.0), x_at(&chart, 6.0));
    let (bottom, top) = (y_at(&chart, 10.0), y_at(&chart, 12.0));
    let (mid_x, mid_y) = ((left + right) / 2.0, (top + bottom) / 2.0);
    assert!(chart.hit_test_drawing(mid_x, mid_y).is_none());
    assert!(chart.drawing_apply_options(id, r#"{"middle_line_visible":true}"#));
    assert_eq!(
        chart.hit_test_drawing(mid_x, mid_y).map(|hit| hit.id),
        Some(id)
    );
    assert!(chart.hit_test_drawing(mid_x, mid_y + 12.0).is_none());
}

#[test]
fn rectangle_shows_eight_anchors_with_directional_cursors() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::Rectangle,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.0,
                },
                DrawingPoint {
                    logical: 6.0,
                    price: 12.0,
                },
            ],
            None,
        )
        .unwrap();
    chart.set_selected_drawing(Some(id));
    let (left, right) = (x_at(&chart, 2.0), x_at(&chart, 6.0));
    let (bottom, top) = (y_at(&chart, 10.0), y_at(&chart, 12.0));
    let (mx, my) = ((left + right) / 2.0, (top + bottom) / 2.0);
    // Clock order from the top-left: corners get diagonal cursors, midpoints straight ones.
    let cases: [((f64, f64), usize, &str); 8] = [
        ((left, top), 0, "nwse-resize"),
        ((mx, top), 1, "ns-resize"),
        ((right, top), 2, "nesw-resize"),
        ((right, my), 3, "ew-resize"),
        ((right, bottom), 4, "nwse-resize"),
        ((mx, bottom), 5, "ns-resize"),
        ((left, bottom), 6, "nesw-resize"),
        ((left, my), 7, "ew-resize"),
    ];
    for ((x, y), index, cursor) in cases {
        let hit = chart.hit_test_drawing(x, y).unwrap();
        assert_eq!(hit.part, DrawingDragPart::Anchor(index), "anchor {index}");
        assert_eq!(hit.cursor, cursor, "anchor {index} cursor");
    }
    // Unselected, the same anchor point hits nothing (the middle is not a body surface).
    chart.set_selected_drawing(None);
    assert!(chart.hit_test_drawing(mx, top).is_some()); // the frame band still bodies
}

#[test]
fn rectangle_anchor_drags_resize_independently_and_flip_across_the_opposite_side() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::Rectangle,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.0,
                },
                DrawingPoint {
                    logical: 6.0,
                    price: 12.0,
                },
            ],
            None,
        )
        .unwrap();
    chart.set_selected_drawing(Some(id));
    let (left, right) = (x_at(&chart, 2.0), x_at(&chart, 6.0));
    let (bottom, top) = (y_at(&chart, 10.0), y_at(&chart, 12.0));
    let mx = (left + right) / 2.0;
    let box_of = |chart: &ChartEngine| {
        let d = chart.drawings.iter().find(|d| d.id == id).unwrap();
        let px = chart.drawing_px(d).unwrap();
        (
            px[0].0.min(px[1].0),
            px[0].1.min(px[1].1),
            px[0].0.max(px[1].0),
            px[0].1.max(px[1].1),
        )
    };

    // Top-mid anchor (1) drag: only the top edge moves; x sides stay.
    let close = |a: f64, b: f64| (a - b).abs() < 1e-6; // px→logical→px round-trip fuzz
    // A dragged edge lands on the 0.01 price tick under the cursor.
    let on_tick = |chart: &ChartEngine, y: f64| {
        let price = chart.series_coordinate_to_price(0, y).unwrap();
        y_at(chart, (price / 0.01).round() * 0.01)
    };
    assert!(chart.drawing_drag_start_at(mx, top));
    chart.drawing_drag_to(mx + 30.0, top - 40.0, DrawingModifiers::default());
    chart.drawing_drag_end();
    let (l, t, r, b) = box_of(&chart);
    assert!(close(l, left) && close(r, right));
    assert!(close(t, on_tick(&chart, top - 40.0)));
    assert!(close(b, bottom));

    // Top-mid dragged BELOW the bottom edge: the box flips — the bottom edge holds, the
    // dragged edge becomes the new bottom.
    assert!(chart.drawing_drag_start_at(mx, t));
    chart.drawing_drag_to(mx, bottom + 50.0, DrawingModifiers::default());
    chart.drawing_drag_end();
    let (l, t2, r, b2) = box_of(&chart);
    assert!(close(l, left) && close(r, right));
    assert!(
        close(t2, bottom),
        "the opposite edge stays put through the flip"
    );
    assert!(close(b2, on_tick(&chart, bottom + 50.0)));

    // Corner (4 = bottom-right) drag past the top-left: both axes flip independently. The
    // dragged x lands on the bar slot under the cursor.
    assert!(chart.drawing_drag_start_at(r, b2));
    chart.drawing_drag_to(
        left - chart.bar_spacing() - 3.0,
        t2 - 60.0,
        DrawingModifiers::default(),
    );
    chart.drawing_drag_end();
    let (l3, t3, r3, b3) = box_of(&chart);
    assert!(
        close(r3, left),
        "the fixed corner side holds through the flip"
    );
    assert!(close(b3, t2));
    assert!(
        close(l3, x_at(&chart, 1.0)),
        "{l3} vs {}",
        x_at(&chart, 1.0)
    );
    assert!(close(t3, on_tick(&chart, t2 - 60.0)));
}

#[test]
fn text_hit_uses_measured_box() {
    let mut chart = settled_chart();
    // Host-style measure hook: 0.5 em per glyph (replaces the 0.6 estimate).
    chart.set_text_measure(Some(Box::new(|text, size, _family, _weight, _italic| {
        text.chars().count() as f64 * size * 0.5
    })));
    let id = chart
        .add_drawing(
            DrawingKind::Text,
            0,
            vec![DrawingPoint {
                logical: 5.0,
                price: 11.0,
            }],
            Some(r#"{"text":"abcd","text_size":20}"#),
        )
        .unwrap();
    let (ax, ay) = (x_at(&chart, 5.0), y_at(&chart, 11.0));
    // Center/middle placement: the 40×24 box centers on the anchor, plus the container's
    // 4 px padding and 2 px editing border on every side.
    assert_eq!(chart.hit_test_drawing(ax, ay).unwrap().id, id);
    assert_eq!(chart.hit_test_drawing(ax + 19.0, ay).unwrap().id, id);
    assert_eq!(chart.hit_test_drawing(ax + 23.0, ay).unwrap().id, id);
    assert_eq!(chart.hit_test_drawing(ax + 25.0, ay).unwrap().id, id);
    assert!(chart.hit_test_drawing(ax + 27.0, ay).is_none());
    assert_eq!(chart.hit_test_drawing(ax, ay + 17.0).unwrap().id, id);
    assert!(chart.hit_test_drawing(ax, ay + 19.0).is_none());
}

#[test]
fn anchors_hit_only_when_selected() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    let (x1, y1) = (x_at(&chart, 2.0), y_at(&chart, 10.5));
    // Unselected: the anchor point hits as Body (it lies on the stroke).
    let hit = chart.hit_test_drawing(x1, y1).unwrap();
    assert_eq!(hit.part, DrawingDragPart::Body);
    // Selected: the same point hits as Anchor(0) with the pointer cursor.
    chart.set_selected_drawing(Some(id));
    let hit = chart.hit_test_drawing(x1, y1).unwrap();
    assert_eq!(hit.part, DrawingDragPart::Anchor(0));
    assert_eq!(hit.cursor, "pointer");
    // A point on the stroke outside the handle radius hits the body, not the anchor.
    let (x2, y2) = (x_at(&chart, 7.0), y_at(&chart, 12.5));
    let on_stroke = (x1 + (x2 - x1) * 0.05, y1 + (y2 - y1) * 0.05);
    let hit = chart.hit_test_drawing(on_stroke.0, on_stroke.1).unwrap();
    assert_eq!(hit.part, DrawingDragPart::Body);
}

#[test]
fn topmost_drawing_wins() {
    let mut chart = settled_chart();
    let first = add_trend(&mut chart);
    // A second trend line directly over the first (later = on top).
    let second = add_trend(&mut chart);
    let (x1, y1) = (x_at(&chart, 2.0), y_at(&chart, 10.5));
    let (x2, y2) = (x_at(&chart, 7.0), y_at(&chart, 12.5));
    let hit = chart
        .hit_test_drawing((x1 + x2) / 2.0, (y1 + y2) / 2.0)
        .unwrap();
    assert_eq!(hit.id, second);
    chart.remove_drawing(second);
    let hit = chart
        .hit_test_drawing((x1 + x2) / 2.0, (y1 + y2) / 2.0)
        .unwrap();
    assert_eq!(hit.id, first);
}

#[test]
fn anchor_drag_reanchors_one_point() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    chart.set_selected_drawing(Some(id));
    let (x1, y1) = (x_at(&chart, 2.0), y_at(&chart, 10.5));
    assert!(chart.drawing_drag_start_at(x1, y1));
    // Drag anchor 0 to logical 4 / price 12.
    chart.drawing_drag_to(
        x_at(&chart, 4.0),
        y_at(&chart, 12.0),
        DrawingModifiers::default(),
    );
    chart.drawing_drag_end();
    let points = &chart.drawing(id).unwrap().points;
    assert!((points[0].logical - 4.0).abs() < 1e-6);
    assert!((points[0].price - 12.0).abs() < 1e-9);
    // Anchor 1 untouched.
    assert_eq!(points[1].logical, 7.0);
    assert_eq!(points[1].price, 12.5);
    assert!(!chart.drawing_drag_active());
}

#[test]
fn position_controls_have_dedicated_target_entry_extent_and_stop_drag_semantics() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::LongPosition,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 11.5,
                },
                DrawingPoint {
                    logical: 7.0,
                    price: 12.5,
                },
                DrawingPoint {
                    // Stop x is deliberately different: position geometry must not turn it into
                    // a third horizontal corner.
                    logical: 5.0,
                    price: 10.5,
                },
            ],
            None,
        )
        .unwrap();
    chart.set_selected_drawing(Some(id));

    let handles = [
        (x_at(&chart, 2.0), y_at(&chart, 12.5), 0, "ns-resize"),
        (x_at(&chart, 2.0), y_at(&chart, 11.5), 1, "pointer"),
        (x_at(&chart, 7.0), y_at(&chart, 11.5), 2, "ew-resize"),
        (x_at(&chart, 2.0), y_at(&chart, 10.5), 3, "ns-resize"),
    ];
    for (x, y, index, cursor) in handles {
        let hit = chart.hit_test_drawing(x, y).expect("position control hit");
        assert_eq!(hit.part, DrawingDragPart::Anchor(index));
        assert_eq!(hit.cursor, cursor);
    }

    // Target moves vertically only.
    assert!(chart.drawing_drag_start_at(x_at(&chart, 2.0), y_at(&chart, 12.5)));
    chart.drawing_drag_to(
        x_at(&chart, 4.0),
        y_at(&chart, 12.75),
        DrawingModifiers::default(),
    );
    chart.drawing_drag_end();
    let points = &chart.drawing(id).unwrap().points;
    assert_eq!(points[1].logical, 7.0);
    assert!((points[1].price - 12.75).abs() < 1e-9);

    // Horizontal extent moves horizontally only.
    assert!(chart.drawing_drag_start_at(x_at(&chart, 7.0), y_at(&chart, 11.5)));
    chart.drawing_drag_to(
        x_at(&chart, 8.0),
        y_at(&chart, 12.0),
        DrawingModifiers::default(),
    );
    chart.drawing_drag_end();
    let points = &chart.drawing(id).unwrap().points;
    assert!((points[1].logical - 8.0).abs() < 1e-6);
    assert!((points[1].price - 12.75).abs() < 1e-9);

    // Entry/origin moves the origin edge and entry level without moving target/stop prices.
    assert!(chart.drawing_drag_start_at(x_at(&chart, 2.0), y_at(&chart, 11.5)));
    chart.drawing_drag_to(
        x_at(&chart, 3.0),
        y_at(&chart, 11.25),
        DrawingModifiers::default(),
    );
    chart.drawing_drag_end();
    let points = &chart.drawing(id).unwrap().points;
    assert!((points[0].logical - 3.0).abs() < 1e-6);
    assert!((points[0].price - 11.25).abs() < 1e-9);
    assert!((points[2].logical - 3.0).abs() < 1e-6);
    assert!((points[1].price - 12.75).abs() < 1e-9);
    assert!((points[2].price - 10.5).abs() < 1e-9);

    // Stop moves vertically only.
    assert!(chart.drawing_drag_start_at(x_at(&chart, 3.0), y_at(&chart, 10.5)));
    chart.drawing_drag_to(
        x_at(&chart, 6.0),
        y_at(&chart, 10.25),
        DrawingModifiers::default(),
    );
    chart.drawing_drag_end();
    let points = &chart.drawing(id).unwrap().points;
    assert!((points[2].logical - 3.0).abs() < 1e-6);
    assert!((points[2].price - 10.25).abs() < 1e-9);
}

#[test]
fn position_drag_resolves_price_ticks_smaller_than_a_device_pixel() {
    use aeris_charts_core::model::price_range::PriceRange;

    for kind in [DrawingKind::LongPosition, DrawingKind::ShortPosition] {
        for dpr in [1.0, 1.5, 2.0] {
            for part in [
                DrawingDragPart::Body,
                DrawingDragPart::Anchor(0),
                DrawingDragPart::Anchor(1),
                DrawingDragPart::Anchor(3),
            ] {
                let mut chart = settled_chart();
                chart.dpr = dpr;
                chart.panes[0]
                    .price_scale
                    .set_price_range(Some(PriceRange::new(0.0, 30.0)));
                let direction = if kind == DrawingKind::LongPosition {
                    1.0
                } else {
                    -1.0
                };
                let initial = vec![
                    DrawingPoint {
                        logical: 2.0,
                        price: 11.5,
                    },
                    DrawingPoint {
                        logical: 7.0,
                        price: 11.5 + direction,
                    },
                    DrawingPoint {
                        logical: 2.0,
                        price: 11.5 - direction,
                    },
                ];
                let id = chart.add_drawing(kind, 0, initial.clone(), None).unwrap();
                chart.set_selected_drawing(Some(id));
                let px = chart.drawing_px(chart.drawing(id).unwrap()).unwrap();
                let (grab, changed) = match part {
                    DrawingDragPart::Body => ((px[0].0 + 30.0, px[0].1), None),
                    DrawingDragPart::Anchor(0) => ((px[0].0, px[1].1), Some(1)),
                    DrawingDragPart::Anchor(1) => (px[0], Some(0)),
                    DrawingDragPart::Anchor(3) => (px[2], Some(2)),
                    _ => unreachable!(),
                };
                let price = initial[changed.unwrap_or(0)].price;
                let tick_px = y_at(&chart, price + 0.01) - y_at(&chart, price);
                assert!(
                    tick_px.abs() * dpr < 1.0,
                    "fixture must exercise subpixel price ticks"
                );
                assert!(chart.drawing_drag_start_at(grab.0, grab.1));
                assert_eq!(chart.drawing_drag.as_ref().unwrap().part, part);
                chart.drawing_drag_to(grab.0, grab.1 + tick_px * 0.3, DrawingModifiers::default());
                for (before, after) in initial.iter().zip(&chart.drawing(id).unwrap().points) {
                    assert!(
                        (after.price - before.price).abs() < 1e-9,
                        "below half a tick: {kind:?}, {part:?}, DPR {dpr}"
                    );
                }
                chart.drawing_drag_to(grab.0, grab.1 + tick_px * 0.7, DrawingModifiers::default());
                for (index, (before, after)) in initial
                    .iter()
                    .zip(&chart.drawing(id).unwrap().points)
                    .enumerate()
                {
                    let expected = before.price
                        + if changed.is_none() || changed == Some(index) {
                            0.01
                        } else {
                            0.0
                        };
                    assert!(
                        (after.price - expected).abs() < 1e-9,
                        "one exact tick: {kind:?}, {part:?}, DPR {dpr}, {after:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn position_horizontal_drag_follows_crosshair_steps_in_both_directions() {
    for kind in [DrawingKind::LongPosition, DrawingKind::ShortPosition] {
        for spacing in [6.0, 14.25] {
            for part in [
                DrawingDragPart::Body,
                DrawingDragPart::Anchor(1),
                DrawingDragPart::Anchor(2),
            ] {
                let mut chart = settled_chart();
                chart.time_scale.set_bar_spacing(spacing);
                chart.time_scale.set_right_offset(5.0);
                let sign = if kind == DrawingKind::LongPosition {
                    1.0
                } else {
                    -1.0
                };
                let initial = vec![
                    DrawingPoint {
                        logical: 2.0,
                        price: 11.5,
                    },
                    DrawingPoint {
                        logical: 7.0,
                        price: 11.5 + sign,
                    },
                    DrawingPoint {
                        logical: 2.0,
                        price: 11.5 - sign,
                    },
                ];
                let id = chart.add_drawing(kind, 0, initial.clone(), None).unwrap();
                chart.set_selected_drawing(Some(id));
                let px = chart.drawing_px(chart.drawing(id).unwrap()).unwrap();
                let grab = match part {
                    DrawingDragPart::Body => (px[0].0 + (px[1].0 - px[0].0) * 0.37, px[0].1),
                    DrawingDragPart::Anchor(1) => px[0],
                    DrawingDragPart::Anchor(2) => (px[1].0, px[0].1),
                    _ => unreachable!(),
                };
                assert!(chart.drawing_drag_start_at(grab.0, grab.1));
                assert_eq!(chart.drawing_drag.as_ref().unwrap().part, part);
                let cursor_start = chart.snapped_crosshair_index(grab.0);
                for fraction in [0.2, 0.4, 0.7, 1.2, 1.7, -0.2, -0.4, -0.7, -1.2, -1.7, 8.7] {
                    let x = grab.0 + spacing * fraction;
                    let cursor = chart.snapped_crosshair_index(x);
                    chart.drawing_drag_to(x, grab.1, DrawingModifiers::default());
                    for (index, (before, after)) in initial
                        .iter()
                        .zip(&chart.drawing(id).unwrap().points)
                        .enumerate()
                    {
                        let expected = match part {
                            DrawingDragPart::Body => {
                                before.logical + (cursor - cursor_start) as f64
                            }
                            DrawingDragPart::Anchor(1) if index != 1 => cursor as f64,
                            DrawingDragPart::Anchor(2) if index == 1 => cursor as f64,
                            _ => before.logical,
                        };
                        assert!(
                            (after.logical - expected).abs() < 1e-9,
                            "{kind:?} {part:?}, spacing {spacing}, movement {fraction}: {after:?}, cursor {cursor}"
                        );
                        assert!((after.price - before.price).abs() < 1e-9);
                    }
                }
                assert!(
                    chart
                        .drawing(id)
                        .unwrap()
                        .points
                        .iter()
                        .any(|point| point.logical > 9.0),
                    "time-slot snapping must allow future empty space"
                );
            }
        }
    }
}

#[test]
fn position_creation_and_drag_use_instrument_and_crosshair_ticks() {
    for kind in [DrawingKind::LongPosition, DrawingKind::ShortPosition] {
        let mut chart = settled_chart();
        chart
            .set_instrument_metadata(crate::InstrumentMetadata {
                tick_size: Some(0.25),
                ..Default::default()
            })
            .unwrap();
        assert!(chart.set_drawing_tool(Some(kind), None, None));
        let id = chart
            .drawing_tool_activate(
                x_at(&chart, 4.0) + (x_at(&chart, 5.0) - x_at(&chart, 4.0)) * 0.24,
                y_at(&chart, 11.4),
                DrawingModifiers::default(),
            )
            .created
            .unwrap();
        let initial = chart.drawing(id).unwrap().points.clone();
        assert_eq!(initial[0].logical, 4.0);
        assert!(initial.iter().all(|point| point.logical.fract() == 0.0));
        assert!(
            initial
                .iter()
                .all(|point| (point.price / 0.25 - (point.price / 0.25).round()).abs() < 1e-9)
        );
        let risk = (initial[0].price - initial[2].price).abs();
        let reward = (initial[1].price - initial[0].price).abs();
        assert!(risk > 0.0 && (reward / risk - 2.0).abs() < 1e-9);
        let entry = chart.drawing_px(chart.drawing(id).unwrap()).unwrap()[0];
        let tick_px = y_at(&chart, initial[0].price + 0.25) - entry.1;
        let dx = (x_at(&chart, 5.0) - x_at(&chart, 4.0)) * 0.4;
        let cursor_start = chart.snapped_crosshair_index(entry.0 + 30.0);
        let cursor_end = chart.snapped_crosshair_index(entry.0 + 30.0 + dx);
        assert!(chart.drawing_drag_start_at(entry.0 + 30.0, entry.1));
        chart.drawing_drag_to(
            entry.0 + 30.0 + dx,
            entry.1 + tick_px * 0.7,
            DrawingModifiers::default(),
        );
        for (before, after) in initial.iter().zip(&chart.drawing(id).unwrap().points) {
            assert!((after.price - before.price - 0.25).abs() < 1e-9);
            assert!(
                (after.logical - before.logical - (cursor_end - cursor_start) as f64).abs() < 1e-6
            );
        }
    }
}

#[test]
fn body_drag_moves_all_points_by_the_same_delta() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    let (x1, y1) = (x_at(&chart, 2.0), y_at(&chart, 10.5));
    let (x2, y2) = (x_at(&chart, 7.0), y_at(&chart, 12.5));
    // Grab the segment's middle: a body drag.
    let (mx, my) = ((x1 + x2) / 2.0, (y1 + y2) / 2.0);
    assert!(chart.drawing_drag_start_at(mx, my));
    assert_eq!(chart.selected_drawing(), Some(id)); // grabbing selects
    // Move two bars right and one price unit up (up = negative y).
    let y_unit = y_at(&chart, 11.0) - y_at(&chart, 12.0);
    let dx = x_at(&chart, 4.0) - x_at(&chart, 2.0);
    chart.drawing_drag_to(mx + dx, my - y_unit, DrawingModifiers::default());
    chart.drawing_drag_end();
    let points = &chart.drawing(id).unwrap().points;
    assert!((points[0].logical - 4.0).abs() < 1e-6);
    assert!((points[1].logical - 9.0).abs() < 1e-6);
    assert!((points[0].price - 11.5).abs() < 1e-9);
    assert!((points[1].price - 13.5).abs() < 1e-9);
}

#[test]
fn full_span_kinds_freeze_the_unused_axis_in_drags() {
    let mut chart = settled_chart();
    let hline = chart
        .add_drawing(
            DrawingKind::HorizontalLine,
            0,
            vec![DrawingPoint {
                logical: 3.0,
                price: 11.0,
            }],
            None,
        )
        .unwrap();
    let line_y = y_at(&chart, 11.0);
    // A diagonal body drag moves the line only vertically.
    assert!(chart.drawing_drag_start_at(200.0, line_y));
    chart.drawing_drag_to(500.0, y_at(&chart, 12.0), DrawingModifiers::default());
    chart.drawing_drag_end();
    let point = chart.drawing(hline).unwrap().points[0];
    assert_eq!(point.logical, 3.0);
    assert!((point.price - 12.0).abs() < 1e-9);

    let vline = chart
        .add_drawing(
            DrawingKind::VerticalLine,
            0,
            vec![DrawingPoint {
                logical: 4.0,
                price: 0.0,
            }],
            None,
        )
        .unwrap();
    let x = x_at(&chart, 4.0);
    println!("x={} hit={:?}", x, chart.hit_test_drawing(x, 250.0));
    assert!(chart.drawing_drag_start_at(x, 250.0));
    chart.drawing_drag_to(x_at(&chart, 6.0), 400.0, DrawingModifiers::default());
    chart.drawing_drag_end();
    let point = chart.drawing(vline).unwrap().points[0];
    assert!((point.logical - 6.0).abs() < 1e-6);
    assert_eq!(point.price, 0.0);
}

#[test]
fn creation_flow_commits_after_the_kinds_anchor_count() {
    let mut chart = settled_chart();
    // Not armed: clicks and moves are no-ops.
    assert_eq!(
        chart.drawing_create_click(100.0, 100.0, DrawingModifiers::default()),
        0
    );
    assert!(chart.drawing_create_begin(DrawingKind::TrendLine, Some(r##"{"color":"#ff0000"}"##)));
    assert!(chart.drawing_create_active());
    // First click: pending (-1), and the move preview tracks the mouse.
    let (x1, y1) = (x_at(&chart, 2.0), y_at(&chart, 10.5));
    assert_eq!(
        chart.drawing_create_click(x1, y1, DrawingModifiers::default()),
        -1
    );
    chart.drawing_create_move(
        x_at(&chart, 5.0),
        y_at(&chart, 11.0),
        DrawingModifiers::default(),
    );
    let pending = chart.pending_drawing().unwrap();
    assert_eq!(pending.drawing.points.len(), 1);
    let preview = pending.preview.unwrap();
    assert!((preview.logical - 5.0).abs() < 1e-6);
    assert!((preview.price - 11.0).abs() < 1e-6);
    // Second click commits; the new drawing is left selected.
    let (x2, y2) = (x_at(&chart, 7.0), y_at(&chart, 12.5));
    let id = chart.drawing_create_click(x2, y2, DrawingModifiers::default());
    assert!(id > 0);
    let id = id as DrawingId;
    assert!(!chart.drawing_create_active());
    assert_eq!(chart.selected_drawing(), Some(id));
    let drawing = chart.drawing(id).unwrap();
    assert_eq!(drawing.kind, DrawingKind::TrendLine);
    assert_eq!(drawing.color, "#ff0000");
    assert!((drawing.points[0].logical - 2.0).abs() < 1e-6);
    assert!((drawing.points[1].price - 12.5).abs() < 1e-9);
}

#[test]
fn position_tools_commit_complete_non_overlapping_geometry_on_one_click() {
    let mut chart = settled_chart();
    let click = (x_at(&chart, 4.0), y_at(&chart, 11.5));

    for kind in [DrawingKind::LongPosition, DrawingKind::ShortPosition] {
        assert!(chart.set_drawing_tool(Some(kind), None, None));
        let update = chart.drawing_tool_activate(click.0, click.1, DrawingModifiers::default());
        let id = update
            .created
            .expect("position commits on the first activation");
        assert_eq!(chart.active_drawing_tool(), None);
        assert!(!chart.drawing_create_active());

        let drawing = chart.drawing(id).unwrap();
        assert_eq!(drawing.kind, kind);
        assert_eq!(drawing.points.len(), 3);
        let entry = drawing.points[0];
        let target = drawing.points[1];
        let stop = drawing.points[2];
        assert_eq!(stop.logical, entry.logical, "stop stays on the origin edge");
        assert_ne!(
            target.logical, entry.logical,
            "position has an editable width"
        );
        match kind {
            DrawingKind::LongPosition => {
                assert!(target.price > entry.price);
                assert!(stop.price < entry.price);
            }
            DrawingKind::ShortPosition => {
                assert!(target.price < entry.price);
                assert!(stop.price > entry.price);
            }
            _ => unreachable!(),
        }
        let reward_distance = (target.price - entry.price).abs();
        let risk_distance = (entry.price - stop.price).abs();
        assert!(risk_distance > 0.0);
        assert!(
            ((reward_distance / risk_distance) - 2.0).abs() < 1e-9,
            "single-click position preset must open at an asymmetric 2:1 reward/risk ratio"
        );
    }
}

#[test]
fn position_input_normalization_prevents_same_side_or_nested_regions() {
    let mut chart = settled_chart();
    let long = chart
        .add_drawing(
            DrawingKind::LongPosition,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 11.0,
                },
                DrawingPoint {
                    logical: 7.0,
                    price: 9.0,
                },
                DrawingPoint {
                    logical: 5.0,
                    price: 13.0,
                },
            ],
            None,
        )
        .unwrap();
    let points = &chart.drawing(long).unwrap().points;
    assert!(points[1].price > points[0].price);
    assert!(points[2].price < points[0].price);
    assert_eq!(points[2].logical, points[0].logical);

    assert!(chart.drawing_set_points(
        long,
        r#"[{"logical":3,"price":11},{"logical":8,"price":10},{"logical":6,"price":12}]"#,
    ));
    let points = &chart.drawing(long).unwrap().points;
    assert!(points[1].price > points[0].price);
    assert!(points[2].price < points[0].price);
    assert_eq!(points[2].logical, points[0].logical);
}

#[test]
fn drawing_tool_controller_routes_placement_classes_without_host_kind_branches() {
    let mut chart = settled_chart();
    let first = (x_at(&chart, 2.0), y_at(&chart, 10.5));
    let second = (x_at(&chart, 7.0), y_at(&chart, 12.5));

    // Fixed click anchors: pointer lifecycle is consumed, activations own semantic placement.
    assert!(chart.set_drawing_tool(
        Some(DrawingKind::TrendLine),
        Some(r##"{"color":"#ff0000"}"##),
        None,
    ));
    let down = chart.drawing_tool_pointer_down(first.0, first.1, DrawingModifiers::default());
    assert!(down.consumed);
    assert_eq!(down.created, None);
    assert!(!down.pointer_capture);
    let first_click = chart.drawing_tool_activate(first.0, first.1, DrawingModifiers::default());
    assert!(first_click.consumed && first_click.changed);
    assert_eq!(first_click.created, None);
    chart.drawing_tool_pointer_move(second.0, second.1, DrawingModifiers::default(), false);
    assert!(chart.drawing_create_active());
    let second_click = chart.drawing_tool_activate(second.0, second.1, DrawingModifiers::default());
    let trend = second_click.created.expect("second fixed anchor commits");
    assert_eq!(chart.active_drawing_tool(), None);
    assert_eq!(chart.drawing(trend).unwrap().kind, DrawingKind::TrendLine);

    // Press placement is tool metadata, not a host special case.
    assert!(chart.set_drawing_tool(Some(DrawingKind::Text), None, None));
    let text = chart.drawing_tool_pointer_down(first.0, first.1, DrawingModifiers::default());
    let text_id = text.created.expect("press-anchored text commits on press");
    assert!(text.request_text_edit);
    assert!(chart.drawing_requests_text_edit(text_id));
    assert_eq!(chart.active_drawing_tool(), None);

    // Freehand owns a captured pointer stream and commits on release.
    assert!(chart.set_drawing_tool(Some(DrawingKind::Brush), None, None));
    let brush_down = chart.drawing_tool_pointer_down(first.0, first.1, DrawingModifiers::default());
    assert!(brush_down.pointer_capture);
    assert!(chart.drawing_tool_capture_active());
    assert!(
        chart
            .drawing_tool_pointer_move(second.0, second.1, DrawingModifiers::default(), true)
            .changed
    );
    let release = (x_at(&chart, 8.0), y_at(&chart, 11.5));
    let brush_up = chart.drawing_tool_pointer_up(release.0, release.1, DrawingModifiers::default());
    let brush = brush_up.created.expect("freehand commits on release");
    let brush_drawing = chart.drawing(brush).unwrap();
    assert_eq!(brush_drawing.kind, DrawingKind::Brush);
    let final_point = brush_drawing.points.last().unwrap();
    assert!((final_point.logical - 8.0).abs() < 1e-6);
    assert!((final_point.price - 11.5).abs() < 1e-6);
    assert_eq!(
        chart.active_drawing_tool(),
        Some(DrawingKind::Brush),
        "freehand tools stay armed between strokes"
    );
    assert!(!chart.drawing_tool_capture_active());
    let second_stroke =
        chart.drawing_tool_pointer_down(first.0, first.1, DrawingModifiers::default());
    assert!(second_stroke.pointer_capture);
    chart.drawing_tool_pointer_move(second.0, second.1, DrawingModifiers::default(), true);
    let second_brush = chart
        .drawing_tool_pointer_up(release.0, release.1, DrawingModifiers::default())
        .created
        .expect("the still-armed brush commits a second stroke");
    assert_ne!(second_brush, brush);
    assert!(chart.cancel_drawing_tool());
    assert_eq!(chart.active_drawing_tool(), None);

    // Variable sequences use the same activation route and an explicit generic finish action.
    assert!(chart.set_drawing_tool(Some(DrawingKind::Path), None, None));
    assert!(chart.drawing_tool_sequence_active());
    assert_eq!(
        chart
            .drawing_tool_activate(first.0, first.1, DrawingModifiers::default())
            .created,
        None
    );
    assert_eq!(
        chart
            .drawing_tool_activate(second.0, second.1, DrawingModifiers::default())
            .created,
        None
    );
    let path = chart
        .drawing_tool_finish()
        .created
        .expect("valid variable sequence commits on finish");
    assert_eq!(chart.drawing(path).unwrap().kind, DrawingKind::Path);
    assert_eq!(chart.active_drawing_tool(), None);
}

#[test]
fn drawing_tool_controller_enforces_pane_constraint_and_preserves_arm_on_capture_cancel() {
    let mut chart = settled_chart();
    chart.add_pane(true);
    chart.build_frame();
    let first_pane_y = chart.panes[0].top + chart.panes[0].height * 0.5;
    let second_pane_y = chart.panes[1].top + chart.panes[1].height * 0.5;

    assert!(chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, Some(0)));
    let rejected = chart.drawing_tool_activate(100.0, second_pane_y, DrawingModifiers::default());
    assert!(rejected.consumed);
    assert_eq!(rejected.created, None);
    assert!(!chart.drawing_create_active());
    let accepted = chart.drawing_tool_activate(100.0, first_pane_y, DrawingModifiers::default());
    assert!(accepted.changed);
    assert!(chart.drawing_create_active());
    assert_eq!(chart.pending_drawing().unwrap().drawing.pane_index, 0);

    chart.cancel_drawing_creation();
    assert!(!chart.drawing_create_active());
    assert_eq!(chart.active_drawing_tool(), Some(DrawingKind::TrendLine));
    assert_eq!(chart.active_drawing_tool_pane(), Some(0));

    chart.cancel_drawing_tool();
    assert_eq!(chart.active_drawing_tool(), None);
}

#[test]
fn path_creation_requires_finish_and_supports_pop_and_history() {
    let mut chart = settled_chart();
    assert!(chart.drawing_create_begin(DrawingKind::Path, None));

    let first = (x_at(&chart, 2.0), y_at(&chart, 10.5));
    let second = (x_at(&chart, 4.0), y_at(&chart, 12.5));
    let third = (x_at(&chart, 7.0), y_at(&chart, 11.0));
    assert_eq!(
        chart.drawing_create_click(first.0, first.1, DrawingModifiers::default()),
        -1
    );
    assert_eq!(chart.drawing_create_finish(), 0);
    assert!(chart.drawing_create_active());
    assert_eq!(
        chart.drawing_create_click(second.0, second.1, DrawingModifiers::default()),
        -1
    );
    assert_eq!(
        chart.drawing_create_click(second.0, second.1, DrawingModifiers::default()),
        -1
    );
    assert_eq!(chart.pending_drawing().unwrap().drawing.points.len(), 2);
    assert_eq!(
        chart.drawing_create_click(third.0, third.1, DrawingModifiers::default()),
        -1
    );
    assert_eq!(chart.pending_drawing().unwrap().drawing.points.len(), 3);

    assert!(chart.drawing_create_pop_anchor());
    assert_eq!(chart.pending_drawing().unwrap().drawing.points.len(), 2);
    assert_eq!(
        chart.drawing_create_click(third.0, third.1, DrawingModifiers::default()),
        -1
    );

    let id = chart.drawing_create_finish();
    assert!(id > 0);
    assert!(!chart.drawing_create_active());
    assert_eq!(chart.selected_drawing(), Some(id));
    let drawing = chart.drawing(id).unwrap();
    assert_eq!(drawing.kind, DrawingKind::Path);
    assert_eq!(drawing.points.len(), 3);
    assert!(chart.undo());
    assert!(chart.drawing(id).is_none());
    assert!(chart.redo());
    assert_eq!(chart.drawing(id).unwrap().points.len(), 3);
}

#[test]
fn path_uses_straight_segments_and_every_vertex_is_editable() {
    let mut chart = settled_chart();
    let points = vec![
        DrawingPoint {
            logical: 2.0,
            price: 10.5,
        },
        DrawingPoint {
            logical: 4.0,
            price: 12.5,
        },
        DrawingPoint {
            logical: 7.0,
            price: 11.0,
        },
    ];
    let id = chart
        .add_drawing(DrawingKind::Path, 0, points.clone(), None)
        .unwrap();
    let frame = chart.build_frame();
    assert_eq!(
        frame.panes[0]
            .main
            .iter()
            .filter(|primitive| matches!(
                primitive,
                Prim::Polyline {
                    point_count: 3,
                    line_type: LineType::Simple,
                    ..
                }
            ))
            .count(),
        2
    );
    assert!(
        !frame.panes[0]
            .main
            .iter()
            .any(|primitive| matches!(primitive, Prim::Triangle { .. }))
    );
    let path_px = chart.drawing_px(chart.drawing(id).unwrap()).unwrap();
    let arrow = path_arrow_points(&path_px, chart.drawing(id).unwrap().width, 1.0).unwrap();
    let wing_midpoint = (
        (arrow[0].0 + arrow[1].0) / 2.0,
        (arrow[0].1 + arrow[1].1) / 2.0,
    );
    assert_eq!(
        chart
            .hit_test_drawing(wing_midpoint.0, wing_midpoint.1)
            .unwrap()
            .part,
        DrawingDragPart::Body
    );

    chart.set_selected_drawing(Some(id));
    let middle = (
        x_at(&chart, points[1].logical),
        y_at(&chart, points[1].price),
    );
    assert_eq!(
        chart.hit_test_drawing(middle.0, middle.1),
        Some(DrawingHit {
            id,
            part: DrawingDragPart::Anchor(1),
            cursor: "pointer"
        })
    );
    assert!(chart.drawing_drag_start_at(middle.0, middle.1));
    chart.drawing_drag_to(
        middle.0 + 20.0,
        middle.1 + 10.0,
        DrawingModifiers::default(),
    );
    chart.drawing_drag_end();
    assert_ne!(chart.drawing(id).unwrap().points[1], points[1]);
    assert_eq!(chart.drawing(id).unwrap().points[0], points[0]);
    assert_eq!(chart.drawing(id).unwrap().points[2], points[2]);

    chart.set_selected_drawing(None);
    let updated = chart.drawing(id).unwrap().points.clone();
    let path_px = chart.drawing_px(chart.drawing(id).unwrap()).unwrap();
    let first_px = path_px[0];
    let second_px = path_px[1];
    let segment_mid = (
        (first_px.0 + second_px.0) / 2.0,
        (first_px.1 + second_px.1) / 2.0,
    );
    assert_eq!(
        chart
            .hit_test_drawing(segment_mid.0, segment_mid.1)
            .unwrap()
            .part,
        DrawingDragPart::Body
    );
    assert!(chart.drawing_drag_start_at(segment_mid.0, segment_mid.1));
    chart.drawing_drag_to(
        segment_mid.0 + 2.0 * chart.bar_spacing(),
        segment_mid.1,
        DrawingModifiers::default(),
    );
    chart.drawing_drag_end();
    assert!(
        chart
            .drawing(id)
            .unwrap()
            .points
            .iter()
            .zip(updated)
            .all(|(after, before)| after.logical != before.logical)
    );
}

#[test]
fn official_rectangle_preview_commit_and_axis_views_are_engine_owned() {
    let mut chart = settled_chart();
    let primary = Color::rgb(
        DEFAULT_PRIMARY_RGB.0,
        DEFAULT_PRIMARY_RGB.1,
        DEFAULT_PRIMARY_RGB.2,
    );
    chart.axis_w = 80.0;
    chart.pane_w = 720.0;
    chart.time_scale.set_width(720.0);
    chart.fit_content();
    chart.build_frame();
    let options = r##"{
        "fill_color":"rgba(200,50,100,0.75)",
        "preview_fill_color":"rgba(200,50,100,0.25)",
        "border_visible":false,
        "show_labels":true,
        "axis_bands_visible":true,
        "label_color":"rgba(200,50,100,1)",
        "label_text_color":"#ffffff",
        "snap_time_to_data":true
    }"##;
    assert!(chart.drawing_create_begin(DrawingKind::Rectangle, Some(options)));
    let spacing = x_at(&chart, 3.0) - x_at(&chart, 2.0);
    let first_x = x_at(&chart, 2.0) + spacing * 0.36;
    assert_eq!(
        chart.drawing_create_click(first_x, y_at(&chart, 10.25), DrawingModifiers::default()),
        -1
    );
    chart.drawing_create_move(
        x_at(&chart, 6.0) + spacing * 0.41,
        y_at(&chart, 12.25),
        DrawingModifiers::default(),
    );
    let pending = chart.pending_drawing().unwrap();
    assert_eq!(pending.drawing.points[0].logical, 2.0);
    assert_eq!(pending.preview.unwrap().logical, 6.0);

    let preview = chart.build_frame();
    assert!(preview.panes[0].main.iter().any(|primitive| {
        matches!(primitive, Prim::Rect { color, .. }
            if *color == Color::rgba(200, 50, 100, 64))
    }));
    assert!(!preview.panes[0].main.iter().any(|primitive| {
        matches!(primitive, Prim::RectFrame { color, .. }
            if *color == Color::rgb(200, 50, 100))
    }));
    let preview_axis = chart.build_axis_frame(
        80.0,
        |text, _bold| text.len() as f64 * 7.0,
        |text, _bold| text.len() as f64 * 6.0,
    );
    assert_eq!(preview_axis.bands.len(), 2);
    assert!(preview_axis.bands.iter().any(|band| band.y < chart.pane_h
        && band.color == Color::rgba(primary.r(), primary.g(), primary.b(), 64)));
    assert!(
        preview_axis
            .bands
            .iter()
            .any(|band| band.y >= chart.pane_h && band.color == Color::rgba(200, 50, 100, 32))
    );
    assert_eq!(
        preview_axis
            .labels
            .iter()
            .filter(|label| {
                label.color == Color::rgb(255, 255, 255)
                    && matches!(label.background, Some((.., color)) if color == Color::rgb(200, 50, 100))
            })
            .count(),
        2
    );
    assert_eq!(
        preview_axis
            .labels
            .iter()
            .filter(|label| matches!(label.background, Some((.., color)) if color == primary))
            .count(),
        2
    );

    let id = chart.drawing_create_click(
        x_at(&chart, 6.0) + spacing * 0.41,
        y_at(&chart, 12.25),
        DrawingModifiers::default(),
    );
    assert!(id > 0);
    let drawing = chart.drawing(id as DrawingId).unwrap();
    assert_eq!(drawing.points[0].logical, 2.0);
    assert_eq!(drawing.points[1].logical, 6.0);
    assert!(!drawing.border_visible);

    let committed = chart.build_frame();
    assert!(committed.panes[0].main.iter().any(|primitive| {
        matches!(primitive, Prim::Rect { color, .. }
            if *color == Color::rgba(200, 50, 100, 191))
    }));
    chart.set_selected_drawing(None);
    let committed_axis = chart.build_axis_frame(
        80.0,
        |text, _bold| text.len() as f64 * 7.0,
        |text, _bold| text.len() as f64 * 6.0,
    );
    assert_eq!(committed_axis.bands.len(), 2);
    assert!(
        committed_axis
            .bands
            .iter()
            .all(|band| band.color == Color::rgba(200, 50, 100, 96))
    );
    let mut axis_primitives = Vec::new();
    chart.build_axis_primitives_into(&committed_axis, &mut axis_primitives);
    assert!(axis_primitives.iter().any(|primitive| {
        matches!(primitive, Prim::Rect { color, .. }
            if *color == Color::rgba(200, 50, 100, 96))
    }));
    assert!(
        committed_axis
            .labels
            .iter()
            .any(|label| label.text == "10.25")
    );
    assert!(
        committed_axis
            .labels
            .iter()
            .any(|label| label.text == "12.25")
    );

    let applied = chart
        .series_apply_price_format_json(0, r#"{"type":"price","precision":4,"min_move":0.0001}"#);
    assert!(applied);
    let reformatted_axis = chart.build_axis_frame(
        80.0,
        |text, _bold| text.len() as f64 * 7.0,
        |text, _bold| text.len() as f64 * 6.0,
    );
    assert!(
        reformatted_axis
            .labels
            .iter()
            .any(|label| label.text == "10.2500")
    );
    assert!(
        reformatted_axis
            .labels
            .iter()
            .any(|label| label.text == "12.2500")
    );
    assert_eq!(
        committed_axis
            .labels
            .iter()
            .filter(|label| label.text == "1/1/1970")
            .count(),
        2
    );
}

#[test]
fn selected_rectangle_owns_live_price_scale_territory_by_default() {
    let mut chart = settled_chart();
    chart.axis_w = 80.0;
    chart.pane_w = 720.0;
    chart.time_scale.set_width(720.0);
    chart.fit_content();
    chart.build_frame();
    let id = chart
        .add_drawing(
            DrawingKind::Rectangle,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.25,
                },
                DrawingPoint {
                    logical: 6.0,
                    price: 12.25,
                },
            ],
            None,
        )
        .unwrap();
    chart.set_selected_drawing(None);

    let unselected = chart.build_axis_frame(
        80.0,
        |text, _bold| text.len() as f64 * 7.0,
        |text, _bold| text.len() as f64 * 6.0,
    );
    assert!(unselected.bands.is_empty());
    assert!(!unselected.labels.iter().any(|label| {
        label.background.is_some() && matches!(label.text.as_str(), "10.25" | "12.25")
    }));

    chart.set_selected_drawing(Some(id));
    let selected = chart.build_axis_frame(
        80.0,
        |text, _bold| text.len() as f64 * 7.0,
        |text, _bold| text.len() as f64 * 6.0,
    );
    let primary = Color::rgb(
        DEFAULT_PRIMARY_RGB.0,
        DEFAULT_PRIMARY_RGB.1,
        DEFAULT_PRIMARY_RGB.2,
    );
    assert_eq!(
        selected.bands.len(),
        1,
        "selection adds price territory only"
    );
    assert_eq!(
        selected.bands[0].color,
        Color::rgba(primary.r(), primary.g(), primary.b(), 64)
    );
    assert!(
        selected
            .labels
            .iter()
            .filter(|label| {
                label.background.is_some() && matches!(label.text.as_str(), "10.25" | "12.25")
            })
            .count()
            >= 2
    );
    assert!(
        selected
            .labels
            .iter()
            .filter(|label| {
                label.background.is_some() && matches!(label.text.as_str(), "10.25" | "12.25")
            })
            .all(|label| label.background.unwrap().4 == primary)
    );
    assert!(
        !selected
            .labels
            .iter()
            .any(|label| { label.background.is_some() && label.text.contains('/') })
    );
    let original_price_band = selected
        .bands
        .iter()
        .find(|band| band.y < chart.pane_h)
        .copied()
        .unwrap();

    let first = chart.drawing_point_to_coordinate(id, 0).unwrap();
    assert!(chart.drawing_drag_start_at(first.0, first.1));
    chart.drawing_drag_to(first.0, first.1 + 20.0, DrawingModifiers::default());
    let dragging = chart.build_axis_frame(
        80.0,
        |text, _bold| text.len() as f64 * 7.0,
        |text, _bold| text.len() as f64 * 6.0,
    );
    let dragged_price_band = dragging
        .bands
        .iter()
        .find(|band| band.y < chart.pane_h)
        .copied()
        .unwrap();
    assert_ne!(dragged_price_band, original_price_band);

    chart.drawing_drag_end();
    chart.set_selected_drawing(None);
    let deselected = chart.build_axis_frame(
        80.0,
        |text, _bold| text.len() as f64 * 7.0,
        |text, _bold| text.len() as f64 * 6.0,
    );
    assert!(deselected.bands.is_empty());

    chart.left_axis_w = 80.0;
    chart
        .apply_options(r#"{"leftPriceScale":{"visible":true}}"#)
        .unwrap();
    chart.set_series_price_scale(0, crate::PriceScaleTarget::Overlay);
    assert!(chart.drawing_apply_options(id, r#"{"price_scale_id":"overlay"}"#));
    chart.set_selected_drawing(Some(id));
    let overlay = chart.build_axis_frame(
        80.0,
        |text, _bold| text.len() as f64 * 7.0,
        |text, _bold| text.len() as f64 * 6.0,
    );
    assert_eq!(
        overlay.bands.len(),
        1,
        "active overlay drawings use the default right axis only"
    );
    assert_eq!(overlay.bands[0].x, chart.pane_left + chart.pane_w);
}

#[test]
fn official_rectangle_uses_its_attached_left_scale_for_geometry_interaction_and_axis_views() {
    let mut chart = settled_chart();
    chart.set_series_price_scale(0, crate::PriceScaleTarget::Left);
    chart
        .apply_options(r#"{"leftPriceScale":{"visible":true},"rightPriceScale":{"visible":false}}"#)
        .unwrap();
    chart.left_axis_w = 80.0;
    chart.pane_left = 80.0;
    chart.pane_w = 720.0;
    chart.time_scale.set_width(720.0);
    chart.fit_content();
    chart.build_frame();

    let first = (x_at(&chart, 2.0), y_at(&chart, 10.25));
    let second = (x_at(&chart, 6.0), y_at(&chart, 12.25));
    assert!(chart.drawing_create_begin(
        DrawingKind::Rectangle,
        Some(
            r##"{"price_scale_id":"left","fill_color":"rgba(200,50,100,0.75)","border_visible":false,"show_labels":true,"axis_bands_visible":true}"##,
        ),
    ));
    assert_eq!(
        chart.drawing_create_click(first.0, first.1, DrawingModifiers::default()),
        -1
    );
    let id = chart.drawing_create_click(second.0, second.1, DrawingModifiers::default());
    assert!(id > 0);
    let id = id as DrawingId;
    let drawing = chart.drawing(id).unwrap();
    assert_eq!(drawing.price_scale, DrawingPriceScale::Left);
    assert!((drawing.points[0].price - 10.25).abs() < 1e-9);
    assert!((drawing.points[1].price - 12.25).abs() < 1e-9);
    let converted = chart.drawing_point_to_coordinate(id, 0).unwrap();
    assert!((converted.0 - first.0).abs() < 1e-9);
    assert!((converted.1 - first.1).abs() < 1e-9);

    let midpoint = ((first.0 + second.0) / 2.0, (first.1 + second.1) / 2.0);
    chart.set_selected_drawing(Some(id));
    assert!(chart.drawing_drag_start_at(midpoint.0, midpoint.1));
    chart.drawing_drag_to(midpoint.0, midpoint.1 + 10.0, DrawingModifiers::default());
    chart.drawing_drag_end();
    assert_ne!(chart.drawing(id).unwrap().points[0].price, 10.25);

    let axis = chart.build_axis_frame(
        80.0,
        |text, _bold| text.len() as f64 * 7.0,
        |text, _bold| text.len() as f64 * 6.0,
    );
    let price_band = axis
        .bands
        .iter()
        .find(|band| band.y < chart.pane_h)
        .expect("left price-axis band");
    assert_eq!(price_band.x, chart.pane_left - 15.0);
    assert!(price_band.x + price_band.width <= chart.pane_left);
    assert!(
        axis.labels
            .iter()
            .filter(|label| {
                label.background.is_some()
                    && label.align == crate::AxisTextAlign::Right
                    && label.x < chart.pane_left
            })
            .count()
            >= 2
    );
    assert!(!axis.labels.iter().any(|label| {
        label.background.is_some()
            && label.align == crate::AxisTextAlign::Left
            && label.x > chart.pane_left + chart.pane_w
    }));
}

#[test]
fn live_options_update_pending_drawing_without_losing_anchors() {
    let mut chart = settled_chart();
    assert!(!chart.drawing_create_apply_options(r##"{"width":4.0}"##));
    assert!(chart.drawing_create_begin(
        DrawingKind::TrendLine,
        Some(r##"{"color":"#ff0000","width":2.0}"##),
    ));
    let first = (x_at(&chart, 2.0), y_at(&chart, 10.5));
    assert_eq!(
        chart.drawing_create_click(first.0, first.1, DrawingModifiers::default()),
        -1
    );
    let points_before = chart.pending_drawing().unwrap().drawing.points.clone();
    let preview_before = chart.pending_drawing().unwrap().preview;

    assert!(!chart.drawing_create_apply_options("{"));
    assert!(chart.drawing_create_apply_options(r##"{"width":4.0,"style":"dashed"}"##));
    let pending = chart.pending_drawing().unwrap();
    assert_eq!(pending.drawing.points, points_before);
    assert_eq!(pending.preview, preview_before);
    assert_eq!(pending.drawing.color, "#ff0000");
    assert_eq!(pending.drawing.width, 4.0);
    assert_eq!(pending.drawing.style, LineStyle::Dashed);

    let second = (x_at(&chart, 7.0), y_at(&chart, 12.5));
    let id = chart.drawing_create_click(second.0, second.1, DrawingModifiers::default());
    let drawing = chart.drawing(id as DrawingId).unwrap();
    assert_eq!(drawing.points[0], points_before[0]);
    assert_eq!(drawing.color, "#ff0000");
    assert_eq!(drawing.width, 4.0);
}

#[test]
fn one_anchor_kinds_commit_on_the_first_click() {
    let mut chart = settled_chart();
    assert!(chart.drawing_create_begin(DrawingKind::HorizontalLine, None));
    let id = chart.drawing_create_click(300.0, y_at(&chart, 11.0), DrawingModifiers::default());
    assert!(id > 0);
    assert!(!chart.drawing_create_active());
    let drawing = chart.drawing(id as DrawingId).unwrap();
    assert!((drawing.points[0].price - 11.0).abs() < 1e-9);
}

#[test]
fn creation_cancel_drops_the_pending_drawing() {
    let mut chart = settled_chart();
    assert!(chart.drawing_create_begin(DrawingKind::Rectangle, None));
    assert_eq!(
        chart.drawing_create_click(100.0, 100.0, DrawingModifiers::default()),
        -1
    );
    chart.drawing_create_cancel();
    assert!(!chart.drawing_create_active());
    assert_eq!(chart.drawings().len(), 0);
}

#[test]
fn remove_releases_selection_and_clear_empties_the_store() {
    let mut chart = settled_chart();
    let first = add_trend(&mut chart);
    let second = add_trend(&mut chart);
    chart.set_selected_drawing(Some(second));
    assert!(chart.remove_drawing(second));
    assert_eq!(chart.selected_drawing(), None);
    assert!(!chart.remove_drawing(second));
    assert_eq!(chart.drawings().len(), 1);
    chart.set_selected_drawing(Some(first));
    chart.clear_drawings();
    assert_eq!(chart.drawings().len(), 0);
    assert_eq!(chart.selected_drawing(), None);
    // remove_selected_drawing reports whether anything was selected.
    assert!(!chart.remove_selected_drawing());
    let third = add_trend(&mut chart);
    chart.set_selected_drawing(Some(third));
    assert!(chart.remove_selected_drawing());
    assert_eq!(chart.drawings().len(), 0);
}

#[test]
fn select_drawing_at_arbitrates_click_selection() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    let (x1, y1) = (x_at(&chart, 2.0), y_at(&chart, 10.5));
    let (x2, y2) = (x_at(&chart, 7.0), y_at(&chart, 12.5));
    // A click on the stroke selects; a click on empty space clears.
    assert!(chart.select_drawing_at((x1 + x2) / 2.0, (y1 + y2) / 2.0));
    assert_eq!(chart.selected_drawing(), Some(id));
    assert!(!chart.select_drawing_at(30.0, 30.0));
    assert_eq!(chart.selected_drawing(), None);
}

#[test]
fn drawings_json_lists_in_z_order() {
    let mut chart = settled_chart();
    let first = add_trend(&mut chart);
    let second = chart
        .add_drawing(
            DrawingKind::Text,
            0,
            vec![DrawingPoint {
                logical: 5.0,
                price: 11.0,
            }],
            Some(r#"{"text":"note"}"#),
        )
        .unwrap();
    let list: serde_json::Value = serde_json::from_str(&chart.drawings_json()).unwrap();
    let array = list.as_array().unwrap();
    assert_eq!(array.len(), 2);
    assert_eq!(array[0]["id"], first);
    assert_eq!(array[0]["kind"], "trend_line");
    assert_eq!(array[1]["id"], second);
    assert_eq!(array[1]["kind"], "text");
    assert_eq!(array[1]["text"], "note");
    assert_eq!(array[1]["points"][0]["logical"], 5.0);
}

#[test]
fn hits_are_restricted_to_the_pane_under_the_cursor() {
    let mut chart = settled_chart();
    add_trend(&mut chart);
    // Off the pane entirely (negative x handled by the guard; y below the pane bottom).
    assert!(chart.hit_test_drawing(100.0, -5.0).is_none());
    assert!(chart.hit_test_drawing(-3.0, 100.0).is_none());
    assert!(chart.hit_test_drawing(100.0, chart.pane_h + 5.0).is_none());
}

// --- modifier snaps (magnet / straighten) ---

const MAGNET: DrawingModifiers = DrawingModifiers {
    magnet: true,
    straighten: false,
};
const STRAIGHTEN: DrawingModifiers = DrawingModifiers {
    magnet: false,
    straighten: true,
};
const BOTH: DrawingModifiers = DrawingModifiers {
    magnet: true,
    straighten: true,
};
const NONE: DrawingModifiers = DrawingModifiers {
    magnet: false,
    straighten: false,
};

/// A candle chart with DISTINCT OHLC per bar so the magnet's nearest-of-four choice is visible.
fn ohlc_chart() -> ChartEngine {
    let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
    let times = (0..10).map(|i| (i * 3600) as f64).collect::<Vec<_>>();
    let open = [10.0, 11.0, 12.0, 11.0, 10.0, 11.0, 12.0, 13.0, 12.0, 11.0];
    let high = [11.0, 12.0, 13.0, 12.0, 11.0, 12.0, 13.0, 14.0, 13.0, 12.0];
    let low = [9.0, 10.0, 11.0, 10.0, 9.0, 10.0, 11.0, 12.0, 11.0, 10.0];
    let close = [11.0, 12.0, 11.0, 10.0, 11.0, 12.0, 13.0, 12.0, 11.0, 10.0];
    chart
        .set_series_data(0, &times, &open, &high, &low, &close)
        .unwrap();
    chart.time_scale.set_width(800.0);
    chart.fit_content();
    chart.build_frame();
    chart
}

#[test]
fn magnet_snaps_placement_to_nearest_bar_and_ohlc() {
    let mut chart = ohlc_chart();
    assert!(chart.drawing_create_begin(DrawingKind::TrendLine, None));
    // Click BETWEEN bars 2 and 3. The shared crosshair cell rule keeps the exact boundary on bar 2;
    // its values are {o 12, h 13, l 11, c 11}, and the cursor is nearest its open at 12.
    let x = (x_at(&chart, 2.0) + x_at(&chart, 3.0)) / 2.0;
    let y = y_at(&chart, 12.0) - 1.0; // just above 12 (closer to 12 than to 11 or 13)
    assert_eq!(chart.drawing_create_click(x, y, MAGNET), -1);
    let pending = chart.pending_drawing().unwrap();
    assert_eq!(pending.drawing.points.len(), 1);
    let point = pending.drawing.points[0];
    assert_eq!(point.logical, 2.0, "x uses the crosshair's bar-cell rule");
    assert_eq!(
        point.price, 12.0,
        "price snaps to the nearest of the bar's OHLC"
    );
    // Without the modifier the same click stays raw (fractional logical, unscaled price).
    chart.drawing_create_cancel();
    assert!(chart.drawing_create_begin(DrawingKind::TrendLine, None));
    assert_eq!(chart.drawing_create_click(x, y, NONE), -1);
    let raw = chart.pending_drawing().unwrap().drawing.points[0];
    assert!((raw.logical - 3.0).abs() > 1e-9);
    assert!((raw.price - 12.0).abs() > 1e-9);
}

#[test]
fn drawing_magnet_ignores_derived_indicator_lines() {
    let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
    chart
        .set_series_data(
            0,
            &[1.0, 2.0, 3.0],
            &[10.0, 20.0, 100.0],
            &[10.0, 20.0, 100.0],
            &[10.0, 20.0, 100.0],
            &[10.0, 20.0, 100.0],
        )
        .unwrap();
    let sma = chart.add_sma(0, 2).expect("SMA output");
    chart.time_scale.set_width(800.0);
    chart.fit_content();
    chart.build_frame();

    assert!(chart.drawing_create_begin(DrawingKind::HorizontalLine, None));
    let indicator_plot = chart.data.plot(sma);
    let indicator_row = indicator_plot
        .search(1, MismatchDirection::None)
        .expect("SMA row at logical index 1");
    let indicator_value = indicator_plot.value_at(indicator_row, PlotValueIndex::Close);
    assert_eq!(indicator_value, 15.0);

    let id = chart.drawing_create_click(x_at(&chart, 1.0), y_at(&chart, indicator_value), MAGNET);
    assert!(id > 0);
    assert_eq!(
        chart.drawing(id as DrawingId).unwrap().points[0].price,
        20.0,
        "the derived SMA at 15 must not attract a drawing intended for the source series"
    );
}

#[test]
fn drawing_magnet_mode_snaps_without_the_modifier_by_strength() {
    // Bar 2 reads {o 12, h 13, l 11, c 11}: 12.4 is far (in px) from every field, while 4 px
    // above 12 is inside the weak radius.
    let mut chart = ohlc_chart();
    let x = x_at(&chart, 2.0);
    let far_y = y_at(&chart, 12.4);
    let near_y = y_at(&chart, 12.0) - 4.0;
    assert!((far_y - y_at(&chart, 12.0)).abs() > WEAK_MAGNET_RADIUS_PX);
    let first_anchor = |chart: &mut ChartEngine, magnet: &str, y: f64| {
        assert!(chart.drawing_create_begin(DrawingKind::TrendLine, None));
        assert!(chart.drawing_create_apply_options(&format!(r#"{{"magnet":"{magnet}"}}"#)));
        assert_eq!(chart.drawing_create_click(x, y, NONE), -1);
        let point = chart.pending_drawing().unwrap().drawing.points[0];
        chart.drawing_create_cancel();
        point
    };
    let strong = first_anchor(&mut chart, "strong", far_y);
    assert_eq!((strong.logical, strong.price), (2.0, 12.0));
    let weak_far = first_anchor(&mut chart, "weak", far_y);
    assert!((weak_far.price - 12.4).abs() < 1e-6, "{weak_far:?}");
    let weak_near = first_anchor(&mut chart, "weak", near_y);
    assert_eq!((weak_near.logical, weak_near.price), (2.0, 12.0));
    let off_near = first_anchor(&mut chart, "off", near_y);
    assert!((off_near.price - 12.0).abs() > 1e-6);

    // The creation preview and the crosshair follow the same configured magnet.
    assert!(chart.drawing_create_begin(DrawingKind::TrendLine, None));
    assert!(chart.drawing_create_apply_options(r#"{"magnet":"strong"}"#));
    chart.drawing_create_move(x, far_y, NONE);
    let preview = chart.pending_drawing().unwrap().preview.unwrap();
    assert_eq!(preview.price, 12.0);
    let (from, to) = chart.visible_range_for_frame().unwrap();
    let (crosshair_price, _) = chart.crosshair_snap(0, x, far_y, from, to);
    assert!((crosshair_price - 12.0).abs() < 1e-6, "{crosshair_price}");
    chart.drawing_create_cancel();
    let (free_price, _) = chart.crosshair_snap(0, x, far_y, from, to);
    assert!((free_price - 12.4).abs() < 1e-6, "{free_price}");

    // Dragging an anchor of a Strong drawing snaps without the modifier; Off stays free.
    for (magnet, expected) in [("strong", Some(12.0)), ("off", None)] {
        let id = chart
            .add_drawing(
                DrawingKind::TrendLine,
                0,
                vec![
                    DrawingPoint {
                        logical: 5.0,
                        price: 12.0,
                    },
                    DrawingPoint {
                        logical: 8.0,
                        price: 13.0,
                    },
                ],
                Some(&format!(r#"{{"magnet":"{magnet}"}}"#)),
            )
            .unwrap();
        chart.set_selected_drawing(Some(id));
        assert!(chart.drawing_drag_start_at(x_at(&chart, 8.0), y_at(&chart, 13.0)));
        chart.drawing_drag_to(x, far_y, NONE);
        chart.drawing_drag_end();
        let moved = chart.drawing(id).unwrap().points[1];
        match expected {
            Some(price) => assert_eq!((moved.logical, moved.price), (2.0, price)),
            None => assert!((moved.price - 12.4).abs() < 1e-6, "{moved:?}"),
        }
        assert!(chart.remove_drawing(id));
    }
}

#[test]
fn path_magnet_snaps_every_placed_vertex() {
    let mut chart = ohlc_chart();
    assert!(chart.drawing_create_begin(DrawingKind::Path, None));
    assert_eq!(
        chart.drawing_create_click(x_at(&chart, 2.0), y_at(&chart, 12.9), MAGNET),
        -1
    );
    assert_eq!(
        chart.drawing_create_click(x_at(&chart, 7.0), y_at(&chart, 12.1), MAGNET),
        -1
    );
    let id = chart.drawing_create_finish();
    let drawing = chart.drawing(id).unwrap();
    assert_eq!(
        drawing.points[0],
        DrawingPoint {
            logical: 2.0,
            price: 13.0
        }
    );
    assert_eq!(
        drawing.points[1],
        DrawingPoint {
            logical: 7.0,
            price: 12.0
        }
    );
}

#[test]
fn magnet_off_the_data_keeps_the_raw_point() {
    let mut chart = ohlc_chart();
    assert!(chart.drawing_create_begin(DrawingKind::HorizontalLine, None));
    // Far right of the last bar (logical ~40): no bar to snap to, so the click stands.
    let x = x_at(&chart, 9.0) + 31.0 * 80.0;
    let y = y_at(&chart, 10.75);
    let id = chart.drawing_create_click(x, y, MAGNET);
    assert!(id > 0);
    let point = chart.drawing(id as DrawingId).unwrap().points[0];
    assert!((point.price - 10.75).abs() < 1e-6);
}

#[test]
fn horizontal_line_magnet_uses_the_live_pointer_bar_during_creation_and_editing() {
    let mut chart = ohlc_chart();
    let x7 = x_at(&chart, 7.0);
    let y14 = y_at(&chart, 14.0);

    assert!(chart.drawing_create_begin(DrawingKind::HorizontalLine, None));
    chart.drawing_create_move(x7, y14 + 0.5, MAGNET);
    let preview = chart.pending_drawing().unwrap().preview.unwrap();
    assert_eq!(preview.logical, 7.0);
    assert_eq!(preview.price, 14.0);
    let id = chart.drawing_create_click(x7, y14 + 0.5, MAGNET) as DrawingId;
    assert_ne!(id, 0);
    assert_eq!(chart.drawing(id).unwrap().points[0].price, 14.0);

    // The line spans the pane, but the pointer X still chooses the candle used by the magnet.
    let x2 = x_at(&chart, 2.0);
    let y13 = y_at(&chart, 13.0);
    chart.set_selected_drawing(Some(id));
    assert!(chart.drawing_drag_start_at(x2, y14));
    chart.drawing_drag_to(x2, y13 + 0.5, MAGNET);
    chart.drawing_drag_end();
    let point = chart.drawing(id).unwrap().points[0];
    assert_eq!(
        point.price, 13.0,
        "body drag must snap against the bar under the pointer, not the stored anchor X"
    );
    assert_eq!(
        point.logical, 7.0,
        "the full-width line's stored X is semantic-free"
    );

    // Dragging the selection handle across bars has the same pointer-X semantics.
    assert!(chart.drawing_drag_start_at(x7, y13));
    chart.drawing_drag_to(x_at(&chart, 4.0), y_at(&chart, 9.0) - 0.5, MAGNET);
    chart.drawing_drag_end();
    let point = chart.drawing(id).unwrap().points[0];
    assert_eq!(
        point.price, 9.0,
        "anchor drag must resolve the live pointer bar before freezing the unused logical value"
    );
    assert_eq!(
        point.logical, 7.0,
        "anchor edits must preserve the unused stored X"
    );

    // Horizontal rays use the same live-pointer resolver, but retain their meaningful start X.
    assert!(chart.drawing_create_begin(DrawingKind::HorizontalRay, None));
    chart.drawing_create_move(x2, y13 + 0.5, MAGNET);
    let preview = chart.pending_drawing().unwrap().preview.unwrap();
    assert_eq!(
        preview,
        DrawingPoint {
            logical: 2.0,
            price: 13.0
        }
    );
    let ray = chart.drawing_create_click(x2, y13 + 0.5, MAGNET) as DrawingId;
    assert_eq!(
        chart.drawing(ray).unwrap().points[0],
        DrawingPoint {
            logical: 2.0,
            price: 13.0
        }
    );

    // Without Ctrl, Horizontal Line placement keeps the raw pointer price.
    assert!(chart.drawing_create_begin(DrawingKind::HorizontalLine, None));
    let raw_y = y_at(&chart, 12.4);
    let raw = chart.drawing_create_click(x2, raw_y, NONE) as DrawingId;
    assert!((chart.drawing(raw).unwrap().points[0].price - 12.4).abs() < 1e-6);
}

#[test]
fn straighten_snaps_a_trend_anchor_drag_to_0_45_90() {
    let mut chart = ohlc_chart();
    let id = add_trend(&mut chart); // (2, 10.5) -> (7, 12.5)
    chart.set_selected_drawing(Some(id));
    let (x1, y1) = (x_at(&chart, 2.0), y_at(&chart, 10.5));
    let (x2, y2) = (x_at(&chart, 7.0), y_at(&chart, 12.5));
    // Grab anchor 1 and drag it ALMOST horizontally (slight downward slope): straighten to 0°.
    assert!(chart.drawing_drag_start_at(x2, y2));
    chart.drawing_drag_to(x2 + 60.0, y1 + 6.0, STRAIGHTEN);
    chart.drawing_drag_end();
    let points = &chart.drawing(id).unwrap().points;
    assert_eq!(
        points[1].logical,
        chart.snapped_crosshair_index(x2 + 60.0) as f64
    );
    assert!(
        (points[0].price - points[1].price).abs() < 1e-6,
        "near-horizontal drag straightens to horizontal: {points:?}"
    );
    // Now drag anchor 1 into a steep ~90° direction above anchor 0: straighten to vertical.
    // (Re-grab at the anchor's CURRENT position — the previous drag moved it.)
    let current = chart.drawing(id).unwrap().points[1];
    let (gx, gy) = chart.drawing_to_px(0, current).unwrap();
    assert!(chart.drawing_drag_start_at(gx, gy));
    chart.drawing_drag_to(x1 + 4.0, y1 - 120.0, STRAIGHTEN);
    chart.drawing_drag_end();
    let points = &chart.drawing(id).unwrap().points;
    assert!(
        (points[0].logical - points[1].logical).abs() < 1e-6,
        "near-vertical drag straightens to vertical: {points:?}"
    );
    // 45°: drag so the pixel run is roughly (but not exactly) diagonal.
    let spacing = x_at(&chart, 3.0) - x_at(&chart, 2.0);
    let current = chart.drawing(id).unwrap().points[1];
    let (gx, gy) = chart.drawing_to_px(0, current).unwrap();
    assert!(chart.drawing_drag_start_at(gx, gy));
    chart.drawing_drag_to(x1 + 4.0 * spacing, y1 - 3.6 * spacing, STRAIGHTEN);
    chart.drawing_drag_end();
    let drawing = chart.drawing(id).unwrap();
    assert_eq!(drawing.points[1].logical, 6.0);
    let (ax, ay) = chart.drawing_to_px(0, drawing.points[0]).unwrap();
    let (bx, by) = chart.drawing_to_px(0, drawing.points[1]).unwrap();
    assert!(
        ((bx - ax).abs() - (by - ay).abs()).abs() < 1.0,
        "diagonal drag straightens to 45°: run ({}, {})",
        bx - ax,
        by - ay
    );
    // Toggling the modifier OFF mid-session recomputes from the start snapshot (live response).
    let id2 = add_trend(&mut chart);
    chart.set_selected_drawing(Some(id2));
    assert!(chart.drawing_drag_start_at(x2, y2));
    chart.drawing_drag_to(x2 + 60.0, y1 + 6.0, STRAIGHTEN);
    chart.drawing_drag_to(x2 + 30.0, y2 - 45.0, NONE);
    chart.drawing_drag_end();
    let points = &chart.drawing(id2).unwrap().points;
    assert!(
        (points[0].price - points[1].price).abs() > 1e-6,
        "released: free again"
    );
}

#[test]
fn straighten_constrains_a_body_drag_to_the_dominant_axis() {
    let mut chart = ohlc_chart();
    let id = add_trend(&mut chart);
    let (x1, y1) = (x_at(&chart, 2.0), y_at(&chart, 10.5));
    let (x2, y2) = (x_at(&chart, 7.0), y_at(&chart, 12.5));
    let (mx, my) = ((x1 + x2) / 2.0, (y1 + y2) / 2.0);
    // Mostly-horizontal body drag: the price must not change.
    assert!(chart.drawing_drag_start_at(mx, my));
    chart.drawing_drag_to(mx + 80.0, my + 10.0, STRAIGHTEN);
    chart.drawing_drag_end();
    let points = &chart.drawing(id).unwrap().points;
    assert!((points[0].logical - 2.0).abs() > 0.5, "moved horizontally");
    assert!((points[0].price - 10.5).abs() < 1e-9, "price frozen");
    assert!((points[1].price - 12.5).abs() < 1e-9, "price frozen");
    // Mostly-vertical body drag: the logicals must not change. (Re-grab at the segment's
    // CURRENT midpoint — the previous drag moved it.)
    let drawing = chart.drawing(id).unwrap();
    let (ax, ay) = chart.drawing_to_px(0, drawing.points[0]).unwrap();
    let (bx, by) = chart.drawing_to_px(0, drawing.points[1]).unwrap();
    let (cx, cy) = ((ax + bx) / 2.0, (ay + by) / 2.0);
    let logical_before = drawing.points[0].logical;
    assert!(chart.drawing_drag_start_at(cx, cy));
    chart.drawing_drag_to(cx + 8.0, cy - 70.0, STRAIGHTEN);
    chart.drawing_drag_end();
    let points = &chart.drawing(id).unwrap().points;
    assert!(
        (points[0].logical - logical_before).abs() < 1e-6,
        "logical frozen"
    );
    assert!(
        (points[1].logical - (logical_before + 5.0)).abs() < 1e-6,
        "logical frozen"
    );
}

#[test]
fn straighten_squares_a_rectangle_on_placement_and_drag() {
    let mut chart = ohlc_chart();
    // Placement: the second click with straighten snaps the corner to a square. Keep the drag
    // small enough that the squared corner stays on-pane.
    assert!(chart.drawing_create_begin(DrawingKind::Rectangle, None));
    let (x1, y1) = (x_at(&chart, 2.0), y_at(&chart, 10.0));
    assert_eq!(chart.drawing_create_click(x1, y1, NONE), -1);
    let spacing = x_at(&chart, 3.0) - x_at(&chart, 2.0);
    let id = chart.drawing_create_click(x1 + 2.0 * spacing, y1 - 50.0, BOTH);
    assert!(id > 0);
    let drawing = chart.drawing(id as DrawingId).unwrap();
    let (ax, ay) = chart.drawing_to_px(0, drawing.points[0]).unwrap();
    let (bx, by) = chart.drawing_to_px(0, drawing.points[1]).unwrap();
    assert!(
        ((bx - ax).abs() - (by - ay).abs()).abs() < 1.0,
        "placement straightens to a square: ({}, {})",
        bx - ax,
        by - ay
    );
    // Corner drag with straighten keeps it square.
    chart.set_selected_drawing(Some(id as DrawingId));
    assert!(chart.drawing_drag_start_at(bx, by));
    chart.drawing_drag_to(bx + 60.0, by + 15.0, STRAIGHTEN);
    chart.drawing_drag_end();
    let drawing = chart.drawing(id as DrawingId).unwrap();
    let (cx, cy) = chart.drawing_to_px(0, drawing.points[0]).unwrap();
    let (ddx, ddy) = chart.drawing_to_px(0, drawing.points[1]).unwrap();
    assert!(
        ((ddx - cx).abs() - (ddy - cy).abs()).abs() < 1.0,
        "corner drag keeps the square: ({}, {})",
        ddx - cx,
        ddy - cy
    );
}

/// The crosshair's horizontal line y in the frame (its color is the default crosshair gray).
fn crosshair_hline_y(chart: &mut ChartEngine) -> Option<i32> {
    let frame = chart.build_frame();
    frame.panes[0].main.iter().find_map(|prim| match prim {
        Prim::HLine { y, color, .. }
            if *color
                == Color::rgba(
                    aeris_charts_core::style::DEFAULT_BORDER_PRIMARY_HOVER_RGB.0,
                    aeris_charts_core::style::DEFAULT_BORDER_PRIMARY_HOVER_RGB.1,
                    aeris_charts_core::style::DEFAULT_BORDER_PRIMARY_HOVER_RGB.2,
                    0xff,
                ) =>
        {
            Some(*y)
        }
        _ => None,
    })
}

#[test]
fn ctrl_magnet_snaps_the_crosshair_to_ohlc() {
    let mut chart = ohlc_chart();
    // Cursor on bar 3 ({o 11, h 12, l 10, c 11}) at y 11.8 — nearest its high (12) in px.
    let x = x_at(&chart, 3.0);
    let y_free = y_at(&chart, 11.8);
    chart.crosshair = Some((x, y_free));
    // Normal mode without the flag: the horizontal line follows the raw cursor y.
    assert_eq!(crosshair_hline_y(&mut chart), Some(y_free.round() as i32));
    // A host can forward Ctrl while browsing. Without drawing work it stays at the raw price.
    chart.crosshair_ohlc_magnet = true;
    assert_eq!(crosshair_hline_y(&mut chart), Some(y_free.round() as i32));
    // Drawing creation: Ctrl now resolves the same OHLC candidate as the anchor.
    assert!(chart.drawing_create_begin(DrawingKind::HorizontalLine, None));
    let (from, to) = chart.visible_range_for_frame().unwrap();
    let snapped_y = chart.crosshair_snap(0, x, y_free, from, to).1;
    assert_eq!(snapped_y.round() as i32, y_at(&chart, 12.0).round() as i32);
    assert_eq!(
        crosshair_hline_y(&mut chart),
        Some(snapped_y.round() as i32),
        "the crosshair stays visible on the snapped price while placing"
    );
    let drawing_id = chart.drawing_create_click(x, y_free, MAGNET) as DrawingId;
    let (_, drawing_y) = chart
        .drawing_to_px(0, chart.drawing(drawing_id).unwrap().points[0])
        .unwrap();
    assert_eq!(
        drawing_y.round() as i32,
        snapped_y.round() as i32,
        "crosshair and drawing magnets must resolve the same pixel-space OHLC candidate"
    );
    // Creation finished: free browsing is raw even if the modifier flag remains set.
    assert_eq!(crosshair_hline_y(&mut chart), Some(y_free.round() as i32));
    chart.crosshair_ohlc_magnet = false;
    // Hidden mode stays hidden even with the flag set.
    chart.crosshair_ohlc_magnet = true;
    chart.crosshair_mode = aeris_charts_core::model::magnet::CrosshairMode::Hidden;
    assert_eq!(crosshair_hline_y(&mut chart), None);
}

#[test]
fn ctrl_crosshair_magnet_ignores_external_study_on_price_pane() {
    let mut chart = ohlc_chart();
    let times = (0..10)
        .map(|index| i64::from(index) * 3_600_000_000_000)
        .collect::<Vec<_>>();
    let values = [Some(11.8); 10];
    chart
        .install_external_study_output(
            7,
            0,
            ExternalStudyOutputDescriptor {
                title: "EMA",
                legend_label: None,
                plot: ExternalStudyPlotKind::Line,
                pane: ExternalStudyPaneTarget::Price,
                scale: ExternalStudyScaleTarget::Primary,
                settings_available: true,
                threshold_region: None,
                point_style: ExternalStudyPointStyle::Uniform,
                input_requirements: ExternalStudyInputRequirements::BARS,
            },
            1,
            &times,
            &values,
        )
        .unwrap();
    chart.build_frame();

    let x = x_at(&chart, 3.0);
    chart.crosshair = Some((x, y_at(&chart, 11.8)));
    assert!(chart.drawing_create_begin(DrawingKind::HorizontalLine, None));
    chart.crosshair_ohlc_magnet = true;
    let (from, to) = chart.visible_range_for_frame().unwrap();
    assert_eq!(
        chart
            .crosshair_snap(0, x, y_at(&chart, 11.8), from, to)
            .1
            .round() as i32,
        y_at(&chart, 12.0).round() as i32,
        "the external EMA must remain inspectable without attracting Ctrl magnetism"
    );
}

#[test]
fn ohlc_magnet_snaps_scalar_series_to_the_rendered_value() {
    let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
    chart.convert_series_kind(0, SeriesKind::Area);
    chart
        .set_series_data(
            0,
            &[1.0, 2.0, 3.0],
            &[11.0, 22.0, 31.0],
            &[12.0, 25.0, 32.0],
            &[9.0, 15.0, 29.0],
            &[10.0, 20.0, 30.0],
        )
        .unwrap();
    chart.time_scale.set_width(800.0);
    chart.fit_content();
    chart.build_frame();

    let x = x_at(&chart, 1.0);
    let empty_y = y_at(&chart, 25.0);
    let rendered_y = y_at(&chart, 20.0);
    chart.crosshair = Some((x, empty_y));
    assert!(chart.drawing_create_begin(DrawingKind::HorizontalLine, None));
    chart.crosshair_ohlc_magnet = true;
    let (from, to) = chart.visible_range_for_frame().unwrap();
    assert_eq!(
        chart.crosshair_snap(0, x, empty_y, from, to).1.round() as i32,
        rendered_y.round() as i32,
        "an area series exposes only its rendered close/value to the OHLC magnet"
    );

    let drawing_id = chart.drawing_create_click(x, empty_y, MAGNET) as DrawingId;
    assert!((chart.drawing(drawing_id).unwrap().points[0].price - 20.0).abs() < 1e-9);
}

// --- brush (freehand) ---

fn add_brush(chart: &mut ChartEngine) -> DrawingId {
    chart
        .add_drawing(
            DrawingKind::Brush,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.0,
                },
                DrawingPoint {
                    logical: 4.0,
                    price: 12.0,
                },
                DrawingPoint {
                    logical: 6.0,
                    price: 10.0,
                },
            ],
            None,
        )
        .unwrap()
}

#[test]
fn brush_validates_a_minimum_of_two_points() {
    let mut chart = settled_chart();
    assert!(
        chart
            .add_drawing(
                DrawingKind::Brush,
                0,
                vec![DrawingPoint {
                    logical: 1.0,
                    price: 11.0
                }],
                None,
            )
            .is_none()
    );
    assert!(add_brush(&mut chart) > 0);
    assert_eq!(chart.drawings().len(), 1);
}

#[test]
fn brush_body_hit_follows_the_stroke_and_misses_off_path() {
    let mut chart = settled_chart();
    let id = add_brush(&mut chart);
    // Hits at every vertex and along the segments, misses far away.
    for (logical, price) in [(2.0, 10.0), (4.0, 12.0), (6.0, 10.0)] {
        let hit = chart
            .hit_test_drawing(x_at(&chart, logical), y_at(&chart, price))
            .unwrap();
        assert_eq!(hit.id, id);
        assert_eq!(hit.part, DrawingDragPart::Body);
    }
    // Just off a vertex along the stroke still hits; a clear miss off the path does not.
    assert!(
        chart
            .hit_test_drawing(x_at(&chart, 2.0) + 2.0, y_at(&chart, 10.0))
            .is_some()
    );
    // The straight CHORD midpoint between (2,10) and (4,12) is a MISS beyond tolerance: the
    // smooth curve bends away from the jagged chord — the geometric proof the stroke is drawn
    // (and hit-tested) as a curve, not as jagged segments.
    assert!(
        chart
            .hit_test_drawing(x_at(&chart, 3.0), y_at(&chart, 11.0))
            .is_none(),
        "the smooth curve deviates from the chord midpoint"
    );
    assert!(
        chart
            .hit_test_drawing(x_at(&chart, 3.0), y_at(&chart, 8.0))
            .is_none()
    );
}

#[test]
fn brush_anchors_live_at_the_two_ends_only() {
    let mut chart = settled_chart();
    let id = add_brush(&mut chart);
    chart.set_selected_drawing(Some(id));
    // The two ends hit as Anchor(0) / Anchor(n-1)...
    let first = chart
        .hit_test_drawing(x_at(&chart, 2.0), y_at(&chart, 10.0))
        .unwrap();
    assert_eq!(first.part, DrawingDragPart::Anchor(0));
    let last = chart
        .hit_test_drawing(x_at(&chart, 6.0), y_at(&chart, 10.0))
        .unwrap();
    assert_eq!(last.part, DrawingDragPart::Anchor(2));
    // ...but the middle vertex hits as Body, not an anchor.
    let middle = chart
        .hit_test_drawing(x_at(&chart, 4.0), y_at(&chart, 12.0))
        .unwrap();
    assert_eq!(middle.part, DrawingDragPart::Body);
}

#[test]
fn brush_end_anchor_drag_moves_only_that_endpoint() {
    let mut chart = settled_chart();
    let id = add_brush(&mut chart);
    chart.set_selected_drawing(Some(id));
    assert!(chart.drawing_drag_start_at(x_at(&chart, 6.0), y_at(&chart, 10.0)));
    chart.drawing_drag_to(x_at(&chart, 8.0), y_at(&chart, 12.5), NONE);
    chart.drawing_drag_end();
    let points = &chart.drawing(id).unwrap().points;
    assert_eq!(
        points[0],
        DrawingPoint {
            logical: 2.0,
            price: 10.0
        }
    );
    assert_eq!(
        points[1],
        DrawingPoint {
            logical: 4.0,
            price: 12.0
        }
    );
    assert!((points[2].logical - 8.0).abs() < 1e-6);
    assert!((points[2].price - 12.5).abs() < 1e-6);
}

#[test]
fn brush_body_drag_translates_every_point() {
    let mut chart = settled_chart();
    let id = add_brush(&mut chart);
    // Grab the stroke's middle (a body hit).
    assert!(chart.drawing_drag_start_at(x_at(&chart, 4.0), y_at(&chart, 12.0)));
    let y_unit = y_at(&chart, 11.0) - y_at(&chart, 12.0);
    let dx = x_at(&chart, 3.0) - x_at(&chart, 2.0);
    chart.drawing_drag_to(x_at(&chart, 4.0) + dx, y_at(&chart, 12.0) + y_unit, NONE);
    chart.drawing_drag_end();
    let points = &chart.drawing(id).unwrap().points;
    for (index, (logical, price)) in [(2.0, 10.0), (4.0, 12.0), (6.0, 10.0)].iter().enumerate() {
        assert!((points[index].logical - (logical + 1.0)).abs() < 1e-6);
        assert!((points[index].price - (price - 1.0)).abs() < 1e-6);
    }
}

#[test]
fn brush_renders_as_one_smooth_curved_polyline() {
    let mut chart = settled_chart();
    add_brush(&mut chart);
    let frame = chart.build_frame();
    let polylines: Vec<_> = frame.panes[0]
        .main
        .iter()
        .filter_map(|prim| match prim {
            Prim::Polyline {
                first_point,
                point_count,
                line_type,
                ..
            } => Some((*first_point, *point_count, line_type)),
            _ => None,
        })
        .collect();
    assert_eq!(polylines.len(), 1);
    let (first_point, point_count, line_type) = polylines[0];
    assert_eq!(point_count, 3);
    assert_eq!(
        *line_type,
        aeris_charts_render::draw_list::LineType::Curved,
        "the brush stroke renders as a smooth curve, not jagged segments"
    );
    assert_eq!(first_point as usize, 0);
}

#[test]
fn brush_capture_decimates_input_and_commits_the_live_path() {
    let mut chart = settled_chart();
    assert!(!chart.brush_create_active());
    let start = (x_at(&chart, 2.0), y_at(&chart, 10.0));
    assert!(chart.brush_create_start(Some(r##"{"color":"#123456"}"##), start.0, start.1));
    assert!(chart.brush_create_active());
    // Sub-threshold jitter is decimated (bar spacing is ~80 px here, so 0.5px is noise).
    chart.brush_create_add(start.0 + 0.5, start.1 + 0.5);
    assert_eq!(chart.brush_capture().unwrap().points.len(), 1);
    // A straight drag across four bars with one real corner.
    let spacing = x_at(&chart, 3.0) - x_at(&chart, 2.0);
    for step in 1..=8 {
        chart.brush_create_add(start.0 + step as f64 * spacing * 0.5, start.1);
    }
    chart.brush_create_add(start.0 + 4.5 * spacing, start.1 - 3.0 * spacing);
    chart.brush_create_add(start.0 + 5.0 * spacing, start.1 - 6.0 * spacing);
    // The capture is what the live stroke painted — the commit must not re-shape it.
    let captured: Vec<(f64, f64)> = chart
        .brush_capture()
        .unwrap()
        .points
        .iter()
        .map(|&point| {
            (
                chart.logical_to_coordinate(point.logical).unwrap(),
                chart.series_price_to_coordinate(0, point.price).unwrap(),
            )
        })
        .collect();
    let id = chart.brush_create_end();
    assert!(id > 0);
    assert!(!chart.brush_create_active());
    let drawing = chart.drawing(id).unwrap();
    assert_eq!(drawing.kind, DrawingKind::Brush);
    assert_eq!(drawing.color, "#123456");
    let points = &drawing.points;
    // Every decimated sample survives: the committed path is the live stroke's curve.
    assert!(
        points.len() >= captured.len(),
        "no commit-time thinning: {points:?}"
    );
    assert!(points.len() >= 2);
    assert!((points[0].logical - 2.0).abs() < 1e-6);
    assert!((points[0].price - 10.0).abs() < 1e-6);
    for (anchor, &(x, y)) in points.iter().zip(captured.iter()) {
        let px_x = chart.logical_to_coordinate(anchor.logical).unwrap();
        let px_y = chart.series_price_to_coordinate(0, anchor.price).unwrap();
        assert!((px_x - x).abs() < 1e-6 && (px_y - y).abs() < 1e-6);
    }
    // The stroke is left selected (reference-informed behavior).
    assert_eq!(chart.selected_drawing(), Some(id));
}

#[test]
fn rejected_brush_samples_do_not_rebuild_the_drawings_layer() {
    let mut chart = settled_chart();
    let start = (x_at(&chart, 2.0), y_at(&chart, 10.0));
    assert!(chart.brush_create_start(None, start.0, start.1));
    // Absorb the stroke-start invalidation before measuring.
    chart.build_frame();
    // Sub-threshold jitter: rejected, and the drawings layer must stay clean so hosts repainting
    // per pointer event don't rebuild the scene for nothing.
    assert!(!chart.brush_create_add(start.0 + 0.5, start.1 + 0.5));
    chart.build_frame();
    assert_eq!(chart.frame_build_stats().drawing_rebuilds, 0);
    // A real sample is captured and dirties the layer.
    assert!(chart.brush_create_add(start.0 + 30.0, start.1));
    chart.build_frame();
    assert_eq!(chart.frame_build_stats().drawing_rebuilds, 1);
}

#[test]
fn live_options_update_brush_without_losing_captured_points() {
    let mut chart = settled_chart();
    let start = (x_at(&chart, 2.0), y_at(&chart, 10.0));
    assert!(chart.brush_create_start(
        Some(r##"{"color":"#123456","width":2.0}"##),
        start.0,
        start.1,
    ));
    chart.brush_create_add(x_at(&chart, 4.0), y_at(&chart, 11.0));
    let points_before = chart.brush_capture().unwrap().points.clone();

    assert!(chart.drawing_create_apply_options(r##"{"width":5.0,"style":"dotted"}"##));
    let capture = chart.brush_capture().unwrap();
    assert_eq!(capture.points, points_before);
    assert_eq!(capture.options.color, "#123456");
    assert_eq!(capture.options.width, 5.0);
    assert_eq!(capture.options.style, LineStyle::Dotted);

    let id = chart.brush_create_end();
    let drawing = chart.drawing(id).unwrap();
    assert_eq!(drawing.color, "#123456");
    assert_eq!(drawing.width, 5.0);
    assert!(drawing.points.len() >= 2);
}

#[test]
fn brush_capture_end_discards_a_degenerate_stroke() {
    let mut chart = settled_chart();
    assert!(chart.brush_create_start(None, x_at(&chart, 2.0), y_at(&chart, 10.0)));
    // A click without a drag: one point only — no drawing is committed.
    assert_eq!(chart.brush_create_end(), 0);
    assert_eq!(chart.drawings().len(), 0);
    // No active capture: end is a no-op.
    assert_eq!(chart.brush_create_end(), 0);
    // Cancel drops the capture too.
    assert!(chart.brush_create_start(None, x_at(&chart, 2.0), y_at(&chart, 10.0)));
    chart.brush_create_cancel();
    assert!(!chart.brush_create_active());
}

// --- text tool: placeholder + container ---

/// The text prims emitted for the current drawings (text + color) and the container boxes
/// (fill colors and border frames), from a fresh frame.
type TextPrims = (Vec<(String, Color)>, Vec<(Color, Option<(i32, Color)>)>);

fn text_prims(chart: &mut ChartEngine) -> TextPrims {
    let frame = chart.build_frame();
    let mut texts = Vec::new();
    let mut fills = Vec::new();
    let mut frame_border = None;
    for prim in &frame.panes[0].main {
        match prim {
            Prim::Text { text, color, .. } => texts.push((text.clone(), *color)),
            Prim::Rect { color, .. } => fills.push(*color),
            Prim::RectFrame { border, color, .. } => frame_border = Some((*border, *color)),
            _ => {}
        }
    }
    let boxes = fills.into_iter().map(|fill| (fill, frame_border)).collect();
    (texts, boxes)
}

#[test]
fn empty_text_tool_paints_nothing_but_remains_hittable() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::Text,
            0,
            vec![DrawingPoint {
                logical: 5.0,
                price: 11.0,
            }],
            None,
        )
        .unwrap();
    let (texts, _) = text_prims(&mut chart);
    assert!(texts.is_empty(), "empty text tools paint no canvas ghost");
    // The caret-sized chrome box is still a click target (host opens the editor).
    let hit = chart
        .hit_test_drawing(x_at(&chart, 5.0), y_at(&chart, 11.0))
        .expect("empty text is clickable");
    assert_eq!(hit.id, id);
    assert!(chart.drawing_apply_options(id, r##"{"text":"hello"}"##));
    let (texts, _) = text_prims(&mut chart);
    let (_, color) = texts
        .iter()
        .find(|(t, _)| t == "hello")
        .expect("label rendered");
    assert_eq!(color.a(), 255);
}

#[test]
fn text_styling_options_round_trip_and_render() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::Text,
            0,
            vec![DrawingPoint {
                logical: 5.0,
                price: 11.0,
            }],
            Some(r##"{"text":"styled","text_weight":600,"text_italic":true,"text_color":"#ff0000"}"##),
        )
        .unwrap();
    let options: serde_json::Value =
        serde_json::from_str(&chart.drawing_options_json(id).unwrap()).unwrap();
    assert_eq!(options["text_weight"], 600);
    assert_eq!(options["text_italic"], true);
    // The legacy boolean derives from the weight (semibold and up reads bold).
    assert_eq!(options["text_bold"], true);
    assert_eq!(options["text_color"], "#ff0000");
    // The emitted Prim::Text carries the weight and the italic flag.
    let frame = chart.build_frame();
    let (weight, italic) = frame.panes[0]
        .main
        .iter()
        .find_map(|prim| match prim {
            Prim::Text {
                text,
                weight,
                italic,
                ..
            } if text == "styled" => Some((*weight, *italic)),
            _ => None,
        })
        .expect("label rendered");
    assert_eq!((weight, italic), (600, true));
    // The legacy `text_bold` shorthand maps to 700; an explicit weight wins and is validated.
    assert!(chart.drawing_apply_options(id, r##"{"text_bold":true}"##));
    assert_eq!(chart.drawing(id).unwrap().text_weight, Some(700));
    assert!(chart.drawing_apply_options(id, r##"{"text_weight":500}"##));
    assert_eq!(chart.drawing(id).unwrap().text_weight, Some(500));
    assert!(chart.drawing_apply_options(id, r##"{"text_weight":99}"##));
    assert_eq!(
        chart.drawing(id).unwrap().text_weight,
        Some(500),
        "out of range ignored"
    );
    assert!(chart.drawing_apply_options(id, r##"{"text_bold":false}"##));
    assert_eq!(
        chart.drawing(id).unwrap().text_weight,
        None,
        "bold off resets to normal"
    );
}

#[test]
fn editing_drawing_keeps_the_label_for_overlay_caret() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::Text,
            0,
            vec![DrawingPoint {
                logical: 5.0,
                price: 11.0,
            }],
            Some(r##"{"text":"live"}"##),
        )
        .unwrap();
    let (texts, _) = text_prims(&mut chart);
    assert!(texts.iter().any(|(t, _)| t == "live"));
    // Typing mode: the host wrap owns the border, but the canvas label stays so the
    // transparent editor cannot lift/recolor the glyphs.
    chart.set_editing_drawing(Some(id));
    assert_eq!(chart.editing_drawing(), Some(id));
    let (texts, _) = text_prims(&mut chart);
    assert!(texts.iter().any(|(t, _)| t == "live"));
    chart.set_editing_drawing(None);
    let (texts, _) = text_prims(&mut chart);
    assert!(texts.iter().any(|(t, _)| t == "live"));
}

#[test]
fn text_tool_container_draws_a_crisp_box_behind_the_run() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::Text,
            0,
            vec![DrawingPoint {
                logical: 5.0,
                price: 11.0,
            }],
            Some(r##"{"text":"boxed","box_color":"rgba(255, 0, 0, 0.5)","box_border_color":"#0000ff","box_border_width":2}"##),
        )
        .unwrap();
    let (texts, _) = text_prims(&mut chart);
    assert!(texts.iter().any(|(t, _)| t == "boxed"));
    // Exactly one container fill (candle rects carry their own colors). Idle drawings paint
    // below price series (ordering.rs), so the container border is no longer the frame's last
    // RectFrame — search for it explicitly rather than relying on trailing order.
    let frame = chart.build_frame();
    let fills = frame.panes[0]
        .main
        .iter()
        .filter(|prim| matches!(prim, Prim::Rect { color, .. } if *color == Color::rgba(0xff, 0, 0, 0x80)))
        .count();
    assert_eq!(fills, 1);
    assert!(frame.panes[0].main.iter().any(|prim| matches!(
        prim,
        Prim::RectFrame { border, color, .. } if *border == 2 && *color == Color::rgb(0, 0, 0xff)
    )));
    // Options round-trip the container settings.
    let options: serde_json::Value =
        serde_json::from_str(&chart.drawing_options_json(id).unwrap()).unwrap();
    assert_eq!(options["box_color"], "rgba(255, 0, 0, 0.5)");
    assert_eq!(options["box_border_color"], "#0000ff");
    assert_eq!(options["box_border_width"], 2.0);
    // Clearing both removes the box (candle rects are unaffected, of course).
    assert!(chart.drawing_apply_options(id, r##"{"box_color":"","box_border_color":""}"##));
    let (_, boxes) = text_prims(&mut chart);
    assert!(
        boxes
            .iter()
            .all(|(fill, _)| *fill != Color::rgba(0xff, 0, 0, 0x80))
    );
}

#[test]
fn thousand_mostly_offscreen_drawings_bound_frame_and_hit_work() {
    let mut chart = settled_chart();
    for index in 0..1_000 {
        let logical = if index < 10 {
            2.0 + index as f64 * 0.4
        } else {
            1_000.0 + index as f64 * 10.0
        };
        chart
            .add_drawing(
                DrawingKind::TrendLine,
                0,
                vec![
                    DrawingPoint {
                        logical,
                        price: 10.5,
                    },
                    DrawingPoint {
                        logical: logical + 0.25,
                        price: 11.0,
                    },
                ],
                None,
            )
            .unwrap();
    }

    chart.reset_drawing_work_stats();
    chart.build_frame();
    let frame = chart.drawing_work_stats();
    assert_eq!(frame.drawings_total, 1_000);
    assert_eq!(frame.candidates, 10);
    assert_eq!(frame.visible, 10);
    assert_eq!(frame.geometry_rebuilds, 10);

    chart.reset_drawing_work_stats();
    assert_eq!(chart.hit_test_drawing(5.0, 5.0), None);
    let hit = chart.drawing_work_stats();
    assert_eq!(hit.drawings_total, 1_000);
    assert_eq!(hit.candidates, 0);
    assert_eq!(hit.precise_hit_tests, 0);
}

#[test]
fn every_tool_has_conservative_viewport_inclusion_and_clear_exclusion() {
    let mut chart = settled_chart();
    for kind in [
        DrawingKind::TrendLine,
        DrawingKind::HorizontalLine,
        DrawingKind::HorizontalRay,
        DrawingKind::VerticalLine,
        DrawingKind::Rectangle,
        DrawingKind::Text,
        DrawingKind::Brush,
        DrawingKind::Path,
        DrawingKind::LongPosition,
        DrawingKind::ShortPosition,
    ] {
        let visible = match kind {
            DrawingKind::TrendLine
            | DrawingKind::Rectangle
            | DrawingKind::Brush
            | DrawingKind::Path => vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.5,
                },
                DrawingPoint {
                    logical: 7.0,
                    price: 12.5,
                },
            ],
            DrawingKind::LongPosition | DrawingKind::ShortPosition => vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 11.0,
                },
                DrawingPoint {
                    logical: 7.0,
                    price: 13.0,
                },
                DrawingPoint {
                    logical: 7.0,
                    price: 10.0,
                },
            ],
            _ => vec![DrawingPoint {
                logical: 4.0,
                price: 11.0,
            }],
        };
        let visible_id = chart.add_drawing(kind, 0, visible, None).unwrap();
        assert!(chart.drawing_viewport_candidate_reference(chart.drawing(visible_id).unwrap()));

        let offscreen = match kind {
            DrawingKind::HorizontalLine => vec![DrawingPoint {
                logical: 0.0,
                price: 1_000.0,
            }],
            DrawingKind::TrendLine
            | DrawingKind::Rectangle
            | DrawingKind::Brush
            | DrawingKind::Path => vec![
                DrawingPoint {
                    logical: 1_000.0,
                    price: 1_000.0,
                },
                DrawingPoint {
                    logical: 1_010.0,
                    price: 1_010.0,
                },
            ],
            DrawingKind::LongPosition | DrawingKind::ShortPosition => vec![
                DrawingPoint {
                    logical: 1_000.0,
                    price: 1_000.0,
                },
                DrawingPoint {
                    logical: 1_010.0,
                    price: 1_020.0,
                },
                DrawingPoint {
                    logical: 1_010.0,
                    price: 990.0,
                },
            ],
            _ => vec![DrawingPoint {
                logical: 1_000.0,
                price: 1_000.0,
            }],
        };
        let offscreen_id = chart.add_drawing(kind, 0, offscreen, None).unwrap();
        assert!(
            !chart.drawing_viewport_candidate_reference(chart.drawing(offscreen_id).unwrap()),
            "{kind:?}"
        );
    }
}

#[test]
fn thousand_overlapping_drawings_preserve_the_honest_linear_worst_case() {
    let mut chart = settled_chart();
    for _ in 0..1_000 {
        chart
            .add_drawing(
                DrawingKind::Rectangle,
                0,
                vec![
                    DrawingPoint {
                        logical: 2.0,
                        price: 10.0,
                    },
                    DrawingPoint {
                        logical: 7.0,
                        price: 13.0,
                    },
                ],
                None,
            )
            .unwrap();
    }
    let x = (x_at(&chart, 2.0) + x_at(&chart, 7.0)) / 2.0;
    let y = (y_at(&chart, 10.0) + y_at(&chart, 13.0)) / 2.0;
    chart.reset_drawing_work_stats();
    assert_eq!(chart.hit_test_drawing(x, y), None);
    let work = chart.drawing_work_stats();
    assert_eq!(work.candidates, 1_000);
    assert_eq!(work.precise_hit_tests, 1_000);
}

#[test]
fn long_offscreen_brush_uses_cached_bounds_without_rebuilding_path_geometry() {
    let mut chart = settled_chart();
    let points = (0..10_000)
        .map(|index| DrawingPoint {
            logical: 1_000.0 + index as f64 * 0.01,
            price: 10.0 + (index as f64 * 0.01).sin(),
        })
        .collect();
    chart
        .add_drawing(DrawingKind::Brush, 0, points, None)
        .unwrap();
    // Add enough ordinary drawings to engage the indexed frame path.
    for index in 0..21 {
        chart
            .add_drawing(
                DrawingKind::VerticalLine,
                0,
                vec![DrawingPoint {
                    logical: 2_000.0 + index as f64,
                    price: 10.0,
                }],
                None,
            )
            .unwrap();
    }
    chart.reset_drawing_work_stats();
    chart.build_frame();
    let frame = chart.drawing_work_stats();
    assert_eq!(frame.candidates, 0);
    assert_eq!(frame.geometry_rebuilds, 0);
    chart.reset_drawing_work_stats();
    assert_eq!(chart.hit_test_drawing(400.0, 250.0), None);
    assert_eq!(chart.drawing_work_stats().geometry_rebuilds, 0);
}

#[test]
fn indexed_hit_matches_bruteforce_for_randomized_catalog() {
    let mut chart = settled_chart();
    let kinds = [
        DrawingKind::TrendLine,
        DrawingKind::HorizontalLine,
        DrawingKind::HorizontalRay,
        DrawingKind::VerticalLine,
        DrawingKind::Rectangle,
        DrawingKind::Text,
        DrawingKind::Brush,
        DrawingKind::Path,
        DrawingKind::LongPosition,
        DrawingKind::ShortPosition,
    ];
    let mut state = 0x9e37_79b9_u32;
    let mut random = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        f64::from(state) / f64::from(u32::MAX)
    };
    for index in 0..400 {
        let kind = kinds[index % kinds.len()];
        let first = DrawingPoint {
            logical: random() * 30.0 - 10.0,
            price: random() * 12.0 + 5.0,
        };
        let mut points = vec![first];
        if matches!(
            kind,
            DrawingKind::TrendLine
                | DrawingKind::Rectangle
                | DrawingKind::Brush
                | DrawingKind::Path
                | DrawingKind::LongPosition
                | DrawingKind::ShortPosition
        ) {
            points.push(DrawingPoint {
                logical: first.logical + random() * 8.0,
                price: first.price + random() * 5.0 - 2.5,
            });
        }
        if matches!(kind, DrawingKind::LongPosition | DrawingKind::ShortPosition) {
            points.push(DrawingPoint {
                logical: first.logical + random() * 8.0,
                price: first.price + random() * 5.0 - 2.5,
            });
        }
        chart
            .add_drawing(
                kind,
                0,
                points,
                (kind == DrawingKind::Text).then_some(r#"{"text":"random label"}"#),
            )
            .unwrap();
    }
    for index in 0..2_000 {
        let x = random() * chart.pane_w;
        let y = random() * chart.pane_h;
        assert_eq!(
            chart.hit_test_drawing(x, y),
            chart.hit_test_drawing_bruteforce(x, y),
            "pointer {index} at ({x}, {y})"
        );
    }
}

#[test]
fn candidate_frame_matches_full_reference_across_viewports_and_mutations() {
    let mut chart = settled_chart();
    let kinds = [
        DrawingKind::TrendLine,
        DrawingKind::HorizontalLine,
        DrawingKind::HorizontalRay,
        DrawingKind::VerticalLine,
        DrawingKind::Rectangle,
        DrawingKind::Text,
        DrawingKind::Brush,
        DrawingKind::Path,
        DrawingKind::LongPosition,
        DrawingKind::ShortPosition,
    ];
    let mut ids = Vec::new();
    for index in 0..210 {
        let kind = kinds[index % kinds.len()];
        let logical = index as f64 - 100.0;
        let mut points = vec![DrawingPoint {
            logical,
            price: 8.0 + (index % 50) as f64 * 0.1,
        }];
        if matches!(
            kind,
            DrawingKind::TrendLine
                | DrawingKind::Rectangle
                | DrawingKind::Brush
                | DrawingKind::Path
                | DrawingKind::LongPosition
                | DrawingKind::ShortPosition
        ) {
            points.push(DrawingPoint {
                logical: logical + 4.0,
                price: points[0].price + 1.0,
            });
        }
        if matches!(kind, DrawingKind::LongPosition | DrawingKind::ShortPosition) {
            points.push(DrawingPoint {
                logical: logical + 4.0,
                price: points[0].price - 1.0,
            });
        }
        ids.push(
            chart
                .add_drawing(
                    kind,
                    0,
                    points,
                    (kind == DrawingKind::Text).then_some(r#"{"text":"parity"}"#),
                )
                .unwrap(),
        );
    }

    let assert_parity = |chart: &ChartEngine| {
        let mut optimized_prims = Vec::new();
        let mut optimized_points = Vec::new();
        let mut discard_parts = Vec::new();
        let mut discard_preview = (0usize, 0usize);
        chart.build_drawings_frame_segmented(
            0,
            chart.pane_w.round() as i32,
            1.0,
            1.0,
            &mut optimized_prims,
            &mut optimized_points,
            &mut discard_parts,
            &mut discard_preview,
        );
        let mut reference_prims = Vec::new();
        let mut reference_points = Vec::new();
        chart.build_drawings_frame_reference(
            0,
            chart.pane_w.round() as i32,
            1.0,
            1.0,
            &mut reference_prims,
            &mut reference_points,
        );
        assert_eq!(optimized_prims, reference_prims);
        assert_eq!(optimized_points, reference_points);
    };

    for (from, to) in [(-120.0, -80.0), (-10.0, 10.0), (80.0, 120.0)] {
        chart.set_visible_logical_range(from, to);
        chart.build_frame();
        assert_parity(&chart);
    }
    assert!(chart.drawing_apply_options(ids[70], r#"{"width":8,"text":"changed"}"#));
    assert!(chart.drawing_set_points(
        ids[140],
        r#"[{"logical":0,"price":10},{"logical":8,"price":12}]"#,
    ));
    assert!(chart.remove_drawing(ids[35]));
    chart.dpr = 2.0;
    chart.css_width = 960.0;
    chart.pane_w = 960.0;
    chart.build_frame();
    assert_parity(&chart);
}

#[test]
fn pane_candidates_are_isolated_and_removed_panes_drop_membership() {
    let mut chart = settled_chart();
    for _ in 1..4 {
        let pane = chart.add_pane(true).unwrap();
        let series = chart.add_series(SeriesKind::Line);
        let times = (0..10).map(|index| index as f64).collect::<Vec<_>>();
        let values = vec![10.0; 10];
        chart
            .set_series_data(series, &times, &values, &values, &values, &values)
            .unwrap();
        chart.set_series_pane(series, pane, Some(1.0));
    }
    for pane in 0..4 {
        for index in 0..250 {
            chart
                .add_drawing(
                    DrawingKind::VerticalLine,
                    pane,
                    vec![DrawingPoint {
                        logical: index as f64,
                        price: 10.0,
                    }],
                    None,
                )
                .unwrap();
        }
    }
    chart.build_frame();
    let y = chart.panes[2].top + chart.panes[2].height / 2.0;
    chart.reset_drawing_work_stats();
    let _ = chart.hit_test_drawing(7.0, y);
    assert_eq!(chart.drawing_work_stats().drawings_total, 250);

    assert!(chart.remove_pane(2));
    assert!(
        chart
            .drawings()
            .iter()
            .filter(|drawing| drawing.pane_index == PANELESS)
            .count()
            == 250
    );
    chart.reset_drawing_work_stats();
    let _ = chart.hit_test_drawing(7.0, chart.panes[0].height / 2.0);
    assert_eq!(chart.drawing_work_stats().drawings_total, 250);
}

#[test]
fn selection_crosshair_and_one_drawing_drag_keep_unrelated_geometry_retained() {
    let mut chart = settled_chart();
    let mut first = 0;
    for index in 0..100 {
        let id = chart
            .add_drawing(
                DrawingKind::TrendLine,
                0,
                vec![
                    DrawingPoint {
                        logical: 2.0 + index as f64 * 0.01,
                        price: 10.5,
                    },
                    DrawingPoint {
                        logical: 7.0,
                        price: 12.5,
                    },
                ],
                None,
            )
            .unwrap();
        if index == 0 {
            first = id;
        }
    }
    chart.build_frame();

    chart.reset_drawing_work_stats();
    chart.set_selected_drawing(Some(first));
    chart.build_frame();
    let frame = chart.frame_build_stats();
    // Selecting an empty trend line opens its `+ Add text` prompt in the drawings layer; the
    // other lines keep their retained geometry.
    assert_eq!(frame.drawing_rebuilds, 1);
    assert_eq!(frame.overlay_rebuilds, 1);
    assert!(chart.drawing_work_stats().geometry_rebuilds <= 1);

    chart.reset_drawing_work_stats();
    chart.set_crosshair_at(400.0, 250.0);
    chart.build_frame();
    assert_eq!(chart.frame_build_stats().drawing_rebuilds, 0);
    assert_eq!(chart.drawing_work_stats().geometry_rebuilds, 0);

    let (x, y) = chart.drawing_point_to_coordinate(first, 0).unwrap();
    assert!(chart.drawing_drag_start_at(x, y));
    chart.reset_drawing_work_stats();
    chart.drawing_drag_to(x + 2.0, y + 1.0, DrawingModifiers::default());
    chart.build_frame();
    let work = chart.drawing_work_stats();
    assert_eq!(work.bounds_rebuilds, 1);
    assert_eq!(work.geometry_rebuilds, 1);
}

#[test]
fn drawing_ids_never_wrap_into_a_live_or_sentinel_identity() {
    let mut chart = settled_chart();
    chart.next_drawing_id = DrawingId::MAX;
    assert!(
        chart
            .add_drawing(
                DrawingKind::VerticalLine,
                0,
                vec![DrawingPoint {
                    logical: 1.0,
                    price: 10.0,
                }],
                None,
            )
            .is_none()
    );
    assert!(chart.drawings().is_empty());
    assert_eq!(chart.next_drawing_id, DrawingId::MAX);
}

#[test]
fn drawing_runtime_is_isolated_per_chart_even_when_ids_overlap() {
    let mut first = settled_chart();
    let mut second = settled_chart();
    for index in 0..30 {
        first
            .add_drawing(
                DrawingKind::VerticalLine,
                0,
                vec![DrawingPoint {
                    logical: index as f64,
                    price: 10.0,
                }],
                None,
            )
            .unwrap();
    }
    for index in 0..45 {
        second
            .add_drawing(
                DrawingKind::VerticalLine,
                0,
                vec![DrawingPoint {
                    logical: index as f64,
                    price: 10.0,
                }],
                None,
            )
            .unwrap();
    }

    first.reset_drawing_work_stats();
    second.reset_drawing_work_stats();
    first.build_frame();
    assert_eq!(first.drawing_work_stats().drawings_total, 30);
    assert_eq!(second.drawing_work_stats(), DrawingWorkStats::default());

    second.build_frame();
    assert_eq!(second.drawing_work_stats().drawings_total, 45);
    first.clear_drawings();
    assert_eq!(second.drawings().len(), 45);
}

#[test]
fn position_account_settings_are_atomic_and_survive_history_and_persistence() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::LongPosition,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 11.0,
                },
                DrawingPoint {
                    logical: 6.0,
                    price: 12.0,
                },
                DrawingPoint {
                    logical: 2.0,
                    price: 10.0,
                },
            ],
            None,
        )
        .unwrap();
    assert!(chart.drawing_apply_options(
        id,
        r#"{"position_account_size":2000,"position_risk_percent":2}"#
    ));
    let updated = chart.drawing(id).unwrap().clone();
    assert_eq!(updated.position_account_size, 2000.0);
    assert_eq!(updated.position_risk_percent, 2.0);
    for patch in [
        r#"{"position_account_size":0,"color":"red"}"#,
        r#"{"position_risk_percent":101,"position_account_size":1000}"#,
    ] {
        assert!(!chart.drawing_apply_options(id, patch));
        assert_eq!(chart.drawing(id).unwrap(), &updated);
    }
    assert!(chart.undo());
    assert_eq!(chart.drawing(id).unwrap().position_account_size, 1000.0);
    assert!(chart.redo());
    let saved = chart.export_state_json().unwrap();
    let mut restored = settled_chart();
    restored.import_state_json(&saved).unwrap();
    assert_eq!(restored.drawing(id).unwrap().position_account_size, 2000.0);
    assert_eq!(restored.drawing(id).unwrap().position_risk_percent, 2.0);
    let mut invalid: serde_json::Value = serde_json::from_str(&saved).unwrap();
    invalid["drawings"][0]["style"]["position_risk_percent"] = serde_json::json!(-1.0);
    assert!(restored.import_state_json(&invalid.to_string()).is_err());
    assert_eq!(restored.drawing(id).unwrap().position_risk_percent, 2.0);
}

#[test]
fn a_level_drawings_line_style_restyles_every_painted_level() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::FibonacciRetracement,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.0,
                },
                DrawingPoint {
                    logical: 6.0,
                    price: 12.0,
                },
            ],
            None,
        )
        .unwrap();
    let level_lines = |chart: &mut ChartEngine, style: LineStyle| {
        chart.build_frame().panes[0]
            .main
            .iter()
            .filter(|prim| matches!(prim, Prim::HLine { style: painted, .. } if *painted == style))
            .count()
    };
    let visible = chart
        .drawing(id)
        .unwrap()
        .levels
        .iter()
        .filter(|level| level.visible)
        .count();
    assert!(visible > 0);
    // Fibonacci levels paint dashed by default.
    assert_eq!(level_lines(&mut chart, LineStyle::Dashed), visible);
    assert_eq!(level_lines(&mut chart, LineStyle::Solid), 0);

    assert!(chart.drawing_apply_options(id, r#"{"style":"solid"}"#));
    let drawing = chart.drawing(id).unwrap();
    assert!(drawing.levels.iter().all(|level| level.style == "solid"));
    assert_eq!(level_lines(&mut chart, LineStyle::Solid), visible);
    assert_eq!(level_lines(&mut chart, LineStyle::Dashed), 0);

    // Levels sent alongside the style keep the styles they carry.
    let mut levels = chart.drawing(id).unwrap().levels.clone();
    levels[0].style = "dashed".to_string();
    let patch = serde_json::json!({ "style": "dotted", "levels": levels });
    assert!(chart.drawing_apply_options(id, &patch.to_string()));
    let drawing = chart.drawing(id).unwrap();
    assert_eq!(drawing.style, LineStyle::Dotted);
    assert_eq!(drawing.levels[0].style, "dashed");
    assert!(
        drawing.levels[1..]
            .iter()
            .all(|level| level.style == "solid")
    );
}

// --- measuring tools (price range, date range, date and price range, Shift-click measure) ---

fn pane_texts(chart: &mut ChartEngine) -> Vec<String> {
    chart.build_frame().panes[0]
        .main
        .iter()
        .filter_map(|prim| match prim {
            Prim::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn market_down() -> Color {
    Color::parse_css(aeris_charts_core::style::DEFAULT_NEGATIVE_CSS).unwrap()
}

fn primary() -> Color {
    Color::rgb(
        DEFAULT_PRIMARY_RGB.0,
        DEFAULT_PRIMARY_RGB.1,
        DEFAULT_PRIMARY_RGB.2,
    )
}

fn has_fill(chart: &mut ChartEngine, color: Color) -> bool {
    chart.build_frame().panes[0].main.iter().any(|prim| {
        matches!(prim, Prim::Rect { color: fill, .. }
            if *fill == Color::rgba(color.r(), color.g(), color.b(), 51))
    })
}

fn add_measure(
    chart: &mut ChartEngine,
    kind: DrawingKind,
    from: (f64, f64),
    to: (f64, f64),
) -> DrawingId {
    chart
        .add_drawing(
            kind,
            0,
            vec![
                DrawingPoint {
                    logical: from.0,
                    price: from.1,
                },
                DrawingPoint {
                    logical: to.0,
                    price: to.1,
                },
            ],
            None,
        )
        .unwrap()
}

#[test]
fn measure_tools_have_stable_catalog_identity_and_defaults() {
    for (kind, wire, name) in [
        (DrawingKind::PriceRange, 13, "price_range"),
        (DrawingKind::DateRange, 14, "date_range"),
        (DrawingKind::DatePriceRange, 15, "date_price_range"),
    ] {
        assert_eq!(DrawingKind::from_u8(wire), Some(kind));
        assert_eq!(DrawingKind::from_name(name), Some(kind));
        assert_eq!((kind.to_u8(), kind.name()), (wire, name));
        assert_eq!(kind.anchor_count(), 2);
        assert!(kind.valid_point_count(2) && !kind.valid_point_count(3));
        assert!(kind.is_measure());
        let drawing = Drawing::new(1, kind, 0, Vec::new());
        assert!(drawing.fill_enabled);
        assert_eq!(drawing.width, 1.0);
    }
    let mut unique = DRAWING_TOOL_SPECS
        .iter()
        .map(|spec| spec.wire_id)
        .collect::<Vec<_>>();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), DRAWING_TOOL_SPECS.len());
}

#[test]
fn line_catalog_has_stable_wire_ids_defaults_and_shared_frame_geometry() {
    let cases = [
        (DrawingKind::Ray, 16, "ray", 2),
        (DrawingKind::ExtendedLine, 17, "extended_line", 2),
        (DrawingKind::InfoLine, 18, "info_line", 2),
        (DrawingKind::TrendAngle, 19, "trend_angle", 2),
        (DrawingKind::CrossLine, 20, "cross_line", 1),
        (DrawingKind::ArrowLine, 21, "arrow_line", 2),
    ];
    let mut chart = settled_chart();
    for (kind, wire, name, anchors) in cases {
        assert_eq!(DrawingKind::from_u8(wire), Some(kind));
        assert_eq!(DrawingKind::from_name(name), Some(kind));
        assert_eq!((kind.to_u8(), kind.name()), (wire, name));
        assert_eq!(kind.anchor_count(), anchors);
        let mut points = vec![DrawingPoint {
            logical: 2.0,
            price: 11.0,
        }];
        if anchors == 2 {
            points.push(DrawingPoint {
                logical: 6.0,
                price: 12.0,
            });
        }
        let id = chart.add_drawing(kind, 0, points, None).unwrap();
        let drawing = chart.drawing(id).unwrap();
        assert_eq!(
            drawing.stroke_end == crate::DrawingLineCap::Arrow,
            kind == DrawingKind::ArrowLine
        );
        assert_eq!(
            drawing.labels.len(),
            match kind {
                DrawingKind::InfoLine => 7,
                DrawingKind::TrendAngle => 1,
                _ => 0,
            }
        );
        let schema: serde_json::Value =
            serde_json::from_str(&chart.drawing_property_schema_json(id).unwrap()).unwrap();
        let options: serde_json::Value =
            serde_json::from_str(&chart.drawing_options_json(id).unwrap()).unwrap();
        assert_eq!(schema["kind"], serde_json::json!(name));
        assert_eq!(
            options["stroke_end"],
            serde_json::json!(if kind == DrawingKind::ArrowLine {
                "arrow"
            } else {
                "none"
            })
        );
    }
    let frame = chart.build_frame();
    let main = &frame.panes[0].main;
    assert!(
        main.iter()
            .any(|prim| matches!(prim, Prim::HLine { color, .. } if *color == primary()))
    );
    assert!(
        main.iter()
            .any(|prim| matches!(prim, Prim::VLine { color, .. } if *color == primary()))
    );
    assert!(
        main.iter()
            .any(|prim| matches!(prim, Prim::Text { text, .. } if text.ends_with('°')))
    );
}

#[test]
fn cross_line_hits_both_arms_and_ray_culls_against_its_direction() {
    let mut chart = settled_chart();
    let cross = chart
        .add_drawing(
            DrawingKind::CrossLine,
            0,
            vec![DrawingPoint {
                logical: 4.0,
                price: 11.0,
            }],
            None,
        )
        .unwrap();
    let x = x_at(&chart, 4.0);
    let y = y_at(&chart, 11.0);
    assert_eq!(
        chart.hit_test_drawing(x, y + 100.0).map(|hit| hit.id),
        Some(cross)
    );
    assert_eq!(
        chart.hit_test_drawing(x + 100.0, y).map(|hit| hit.id),
        Some(cross)
    );

    let points = [
        DrawingPoint {
            logical: 1_000.0,
            price: 11.0,
        },
        DrawingPoint {
            logical: 1_001.0,
            price: 12.0,
        },
    ];
    let right = Drawing::new(2, DrawingKind::Ray, 0, points.to_vec());
    assert!(!chart.drawing_viewport_candidate_reference(&right));
    let left = Drawing::new(3, DrawingKind::Ray, 0, points.into_iter().rev().collect());
    assert!(chart.drawing_viewport_candidate_reference(&left));
}

#[test]
fn channel_catalog_renders_shared_band_and_keeps_editable_anchors() {
    let mut chart = settled_chart();
    for (kind, wire, name, count) in [
        (DrawingKind::ParallelChannel, 22, "parallel_channel", 3),
        (DrawingKind::FlatTopChannel, 24, "flat_top_channel", 3),
        (DrawingKind::FlatBottomChannel, 25, "flat_bottom_channel", 3),
        (DrawingKind::DisjointChannel, 26, "disjoint_channel", 4),
    ] {
        assert_eq!(DrawingKind::from_u8(wire), Some(kind));
        assert_eq!(DrawingKind::from_name(name), Some(kind));
        assert_eq!(kind.anchor_count(), count);
        let points = [
            DrawingPoint {
                logical: 2.0,
                price: 10.0,
            },
            DrawingPoint {
                logical: 6.0,
                price: 11.0,
            },
            DrawingPoint {
                logical: 4.0,
                price: 12.0,
            },
            DrawingPoint {
                logical: 6.0,
                price: 13.0,
            },
        ];
        let id = chart
            .add_drawing(kind, 0, points[..count].to_vec(), None)
            .unwrap();
        assert!(chart.drawing(id).unwrap().fill_enabled);
        assert_eq!(chart.drawing(id).unwrap().points.len(), count);
        let frame = chart.build_frame();
        assert!(frame.panes[0].main.iter().any(|prim| {
            if kind == DrawingKind::DisjointChannel {
                matches!(prim, Prim::Triangle { .. })
            } else {
                matches!(prim, Prim::BandFill { point_count: 2, .. })
            }
        }));
        assert!(chart.remove_drawing(id));
    }
}

#[test]
fn polyline_and_highlighter_use_distinct_shared_frame_styles() {
    let mut chart = settled_chart();
    let points = vec![
        DrawingPoint {
            logical: 2.0,
            price: 10.0,
        },
        DrawingPoint {
            logical: 4.0,
            price: 12.0,
        },
        DrawingPoint {
            logical: 6.0,
            price: 11.0,
        },
    ];
    for (kind, wire, name, width, line_type) in [
        (DrawingKind::Polyline, 34, "polyline", 1.0, LineType::Simple),
        (
            DrawingKind::Highlighter,
            35,
            "highlighter",
            22.0,
            LineType::Curved,
        ),
    ] {
        assert_eq!(DrawingKind::from_u8(wire), Some(kind));
        assert_eq!(DrawingKind::from_name(name), Some(kind));
        let id = chart.add_drawing(kind, 0, points.clone(), None).unwrap();
        assert_eq!(chart.drawing(id).unwrap().width, width);
        let frame = chart.build_frame();
        let strokes = frame.panes[0]
            .main
            .iter()
            .filter_map(|prim| match prim {
                Prim::Polyline {
                    point_count,
                    line_type: actual_type,
                    color,
                    ..
                } if *point_count == 3 && *actual_type == line_type => Some(*color),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(strokes.len(), 1);
        assert_eq!(
            strokes[0].a(),
            if kind == DrawingKind::Highlighter {
                64
            } else {
                255
            }
        );
        assert!(chart.remove_drawing(id));
    }
}

#[test]
fn geometric_shape_catalog_emits_frame_primitives_and_property_defaults() {
    let mut chart = settled_chart();
    let anchors = [
        DrawingPoint {
            logical: 2.0,
            price: 10.0,
        },
        DrawingPoint {
            logical: 6.0,
            price: 12.0,
        },
        DrawingPoint {
            logical: 4.0,
            price: 13.0,
        },
        DrawingPoint {
            logical: 7.0,
            price: 10.5,
        },
    ];
    for (kind, wire, name, count, filled) in [
        (
            DrawingKind::RotatedRectangle,
            27,
            "rotated_rectangle",
            3,
            true,
        ),
        (DrawingKind::Ellipse, 28, "ellipse", 2, true),
        (DrawingKind::Circle, 29, "circle", 2, true),
        (DrawingKind::Triangle, 30, "triangle", 3, true),
        (DrawingKind::Arc, 31, "arc", 3, false),
        (DrawingKind::Curve, 32, "curve", 3, false),
        (DrawingKind::DoubleCurve, 33, "double_curve", 4, false),
    ] {
        assert_eq!(DrawingKind::from_u8(wire), Some(kind));
        assert_eq!(DrawingKind::from_name(name), Some(kind));
        assert_eq!(kind.anchor_count(), count);
        let id = chart
            .add_drawing(kind, 0, anchors[..count].to_vec(), None)
            .unwrap();
        assert_eq!(chart.drawing(id).unwrap().fill_enabled, filled);
        let frame = chart.build_frame();
        let main = &frame.panes[0].main;
        assert!(
            main.iter()
                .any(|prim| matches!(prim, Prim::Polyline { .. })),
            "{kind:?}"
        );
        if filled {
            assert!(
                main.iter().any(|prim| matches!(
                    prim,
                    Prim::BandFill { .. } | Prim::Triangle { .. } | Prim::Circle { .. }
                )),
                "{kind:?}"
            );
        }
        let schema: serde_json::Value =
            serde_json::from_str(&chart.drawing_property_schema_json(id).unwrap()).unwrap();
        // Open curves paint no area, so their schema must not offer a background toggle.
        let fill = schema["properties"]
            .as_array()
            .unwrap()
            .iter()
            .find(|property| property["name"] == "fill_enabled");
        assert_eq!(fill.is_some(), filled, "{kind:?}");
        if let Some(fill) = fill {
            assert_eq!(fill["default"], true, "{kind:?}");
        }
        assert!(chart.remove_drawing(id));
    }
}

#[test]
fn offscreen_circles_arcs_and_rotated_rectangles_do_not_enter_the_frame() {
    let chart = settled_chart();
    let points = [
        DrawingPoint {
            logical: 1_000.0,
            price: 11.0,
        },
        DrawingPoint {
            logical: 1_001.0,
            price: 11.0,
        },
        DrawingPoint {
            logical: 1_000.5,
            price: 11.5,
        },
    ];
    for kind in [
        DrawingKind::Circle,
        DrawingKind::Arc,
        DrawingKind::RotatedRectangle,
    ] {
        let drawing = Drawing::new(1, kind, 0, points[..kind.anchor_count()].to_vec());
        assert!(
            !chart.drawing_viewport_candidate_reference(&drawing),
            "{kind:?}"
        );
    }
}

#[test]
fn radial_fibonacci_candidates_follow_the_largest_visible_level() {
    let chart = settled_chart();
    let points = vec![
        DrawingPoint {
            logical: 1_000.0,
            price: 11.0,
        },
        DrawingPoint {
            logical: 1_001.0,
            price: 11.0,
        },
    ];
    for kind in [
        DrawingKind::FibonacciSpeedArcs,
        DrawingKind::FibonacciCircles,
        DrawingKind::FibonacciSpiral,
    ] {
        let mut drawing = Drawing::new(1, kind, 0, points.clone());
        assert!(
            !chart.drawing_viewport_candidate_reference(&drawing),
            "{kind:?}"
        );
        drawing.levels.push(crate::DrawingLevel {
            value: 2_000.0,
            color: String::new(),
            visible: true,
            style: "solid".to_string(),
            fill_between: false,
            fill_color: None,
            label_visible: false,
        });
        assert!(
            chart.drawing_viewport_candidate_reference(&drawing),
            "{kind:?}"
        );
    }
}

#[test]
fn fibonacci_level_controls_move_render_and_hit_together() {
    let mut chart = settled_chart();
    let id = chart.add_drawing(
        DrawingKind::FibonacciRetracement,
        0,
        vec![
            DrawingPoint { logical: 2.0, price: 10.5 },
            DrawingPoint { logical: 6.0, price: 12.5 },
        ],
        Some(r##"{"levels":[{"value":0.25,"color":"#ff00ff","visible":true,"style":"solid","fill_between":false,"label_visible":true}]}"##),
    ).unwrap();
    let x = (x_at(&chart, 2.0) + x_at(&chart, 6.0)) / 2.0;
    let original_y = y_at(&chart, 11.0);
    assert_eq!(
        chart.hit_test_drawing(x, original_y).map(|hit| hit.id),
        Some(id)
    );
    assert!(chart.drawing_apply_options(id, r#"{"level_reverse":true,"level_log_scale":true,"level_show_prices":false,"level_show_percents":false,"level_show_values":true,"level_label_align":"left"}"#));
    let price = 12.5 * (10.5_f64 / 12.5).powf(0.25);
    let adjusted_y = y_at(&chart, price);
    assert_eq!(
        chart.hit_test_drawing(x, adjusted_y).map(|hit| hit.id),
        Some(id)
    );
    assert!(chart.hit_test_drawing(x, original_y).is_none());
    let frame = chart.build_frame();
    assert!(frame.panes[0].main.iter().any(|prim| matches!(prim, Prim::Text { text, align: aeris_charts_render::draw_list::TextAlign::Left, .. } if text == "0.25")));
    let saved = chart.export_state_json().unwrap();
    let mut restored = settled_chart();
    restored.import_state_json(&saved).unwrap();
    assert!(restored.drawing(id).unwrap().level_reverse);
    assert!(restored.drawing(id).unwrap().level_log_scale);
    assert_eq!(restored.drawing(id).unwrap().level_label_align, "left");
    assert!(!chart.drawing_apply_options(id, r#"{"level_label_align":"diagonal"}"#));
}

#[test]
fn reversed_time_and_gann_fan_levels_preserve_their_meaning() {
    let points = vec![
        DrawingPoint {
            logical: 2.0,
            price: 10.0,
        },
        DrawingPoint {
            logical: 6.0,
            price: 12.0,
        },
    ];
    let mut time = Drawing::new(1, DrawingKind::FibonacciTimeZones, 0, points.clone());
    time.level_reverse = true;
    assert_eq!(time.level_value(8.0), -8.0);
    assert_eq!(time.level_value(0.0), 0.0);

    let mut fan = Drawing::new(2, DrawingKind::GannFan, 0, points);
    fan.level_reverse = true;
    assert_eq!(fan.level_value(4.0), 0.25);
    assert_eq!(fan.level_value(0.25), 4.0);
}

#[test]
fn expanded_line_channel_and_shape_kinds_survive_state_round_trip() {
    let mut chart = settled_chart();
    let anchors = [
        DrawingPoint {
            logical: 2.0,
            price: 10.0,
        },
        DrawingPoint {
            logical: 6.0,
            price: 12.0,
        },
        DrawingPoint {
            logical: 4.0,
            price: 13.0,
        },
        DrawingPoint {
            logical: 7.0,
            price: 10.5,
        },
        DrawingPoint {
            logical: 8.0,
            price: 12.5,
        },
        DrawingPoint {
            logical: 9.0,
            price: 11.5,
        },
        DrawingPoint {
            logical: 10.0,
            price: 13.0,
        },
    ];
    for spec in DRAWING_TOOL_SPECS.iter().filter(|spec| spec.wire_id >= 16) {
        let count = spec.placement.minimum_points();
        chart
            .add_drawing(spec.kind, 0, anchors[..count].to_vec(), None)
            .unwrap();
    }
    let original = chart.drawings().to_vec();
    let state = chart.export_state_json().unwrap();
    let mut restored = settled_chart();
    restored.import_state_json(&state).unwrap();
    assert_eq!(restored.drawings(), original);
}

#[test]
fn icon_stamp_uses_named_rgba_asset_and_survives_state_round_trip() {
    let mut chart = settled_chart();
    let anchor = vec![DrawingPoint {
        logical: 4.0,
        price: 11.0,
    }];
    assert!(
        chart
            .add_drawing(
                DrawingKind::IconStamp,
                0,
                anchor.clone(),
                Some(r#"{"icon_size":300}"#)
            )
            .is_none()
    );
    assert!(
        chart
            .add_drawing(DrawingKind::IconStamp, 0, anchor.clone(), Some("{"))
            .is_none()
    );
    let pixels: Arc<[u8]> = vec![255_u8; 4 * 2 * 2].into();
    assert!(!chart.set_drawing_icon("bad", 3, 2, pixels.clone()));
    assert!(chart.set_drawing_icon("mark", 2, 2, pixels.clone()));
    let id = chart
        .add_drawing(
            DrawingKind::IconStamp,
            0,
            anchor,
            Some(r#"{"icon_name":"mark","icon_size":32}"#),
        )
        .unwrap();
    let (x, y) = (x_at(&chart, 4.0), y_at(&chart, 11.0));
    assert_eq!(chart.hit_test_drawing(x, y).unwrap().id, id);
    let frame = chart.build_frame();
    assert!(frame.panes[0].main.iter().any(
        |prim| matches!(prim, Prim::Image { image, .. } if image.width == 2 && image.height == 2)
    ));
    let state = chart.export_state_json().unwrap();
    let mut restored = settled_chart();
    restored.import_state_json(&state).unwrap();
    assert_eq!(
        restored.drawing(id).unwrap().icon_name.as_deref(),
        Some("mark")
    );
    assert!(
        restored.build_frame().panes[0]
            .main
            .iter()
            .any(|prim| matches!(prim, Prim::Rect { .. }))
    );
    assert!(chart.remove_drawing_icon("mark"));
    assert!(
        !chart.build_frame().panes[0]
            .main
            .iter()
            .any(|prim| matches!(prim, Prim::Image { .. }))
    );
}

#[test]
fn icon_registry_caps_names_dimensions_and_replacement_keys() {
    let mut chart = settled_chart();
    let pixels: Arc<[u8]> = vec![0_u8; 4].into();
    assert!(!chart.set_drawing_icon("", 1, 1, pixels.clone()));
    assert!(!chart.set_drawing_icon(&"x".repeat(65), 1, 1, pixels.clone()));
    assert!(!chart.set_drawing_icon("too_big", 97, 1, pixels.clone()));
    for index in 0..MAX_DRAWING_ICONS {
        assert!(chart.set_drawing_icon(&format!("icon_{index}"), 1, 1, pixels.clone()));
    }
    assert!(!chart.set_drawing_icon("extra", 1, 1, pixels.clone()));
    let previous_key = chart.drawing_icons.get("icon_0").unwrap().key;
    assert!(chart.set_drawing_icon("icon_0", 1, 1, pixels.clone()));
    assert_ne!(chart.drawing_icons.get("icon_0").unwrap().key, previous_key);
    assert!(chart.remove_drawing_icon("icon_0"));
    assert!(chart.set_drawing_icon("extra", 1, 1, pixels));
}

#[test]
fn gann_grid_and_fan_share_render_and_hit_geometry() {
    let mut chart = settled_chart();
    let anchors = vec![
        DrawingPoint {
            logical: 2.0,
            price: 10.0,
        },
        DrawingPoint {
            logical: 7.0,
            price: 13.0,
        },
    ];
    for kind in [
        DrawingKind::GannBox,
        DrawingKind::GannSquare,
        DrawingKind::GannSquareFixed,
        DrawingKind::GannFan,
    ] {
        let id = chart.add_drawing(kind, 0, anchors.clone(), None).unwrap();
        let (x, y) = (x_at(&chart, 2.0), y_at(&chart, 10.0));
        assert_eq!(chart.hit_test_drawing(x, y).unwrap().id, id);
        assert!(!chart.drawing(id).unwrap().levels.is_empty());
        chart.remove_drawing(id);
    }
    let fixed = resolve_drawing_geometry(
        DrawingKind::GannSquareFixed,
        &[(10.0, 20.0), (110.0, 70.0)],
        200.0,
        0.0,
        200.0,
        DrawingGeometryOptions::default(),
    )
    .unwrap();
    let DrawingBodyGeometry::GannGrid(grid) = fixed.body else {
        panic!("expected Gann grid")
    };
    let bounds = grid.bounds();
    assert_eq!(bounds.right - bounds.left, bounds.bottom - bounds.top);
}

#[test]
fn gann_square_fan_and_arc_styles_control_frame_hit_and_persistence() {
    let mut chart = settled_chart();
    let id = chart.add_drawing(
        DrawingKind::GannSquare,
        0,
        vec![
            DrawingPoint { logical: 2.0, price: 10.0 },
            DrawingPoint { logical: 7.0, price: 13.0 },
        ],
        Some(r##"{"levels":[],"gann_fans":[{"value":2,"color":"#ff00ff","visible":true,"style":"dashed","fill_between":false,"label_visible":false}],"gann_arcs":[]}"##),
    ).unwrap();
    let ((start_x, start_y), (end_x, end_y)) = {
        let points = chart.drawing_px(chart.drawing(id).unwrap()).unwrap();
        (points[0], points[1])
    };
    let ray = (
        start_x + (end_x - start_x) * 0.25,
        start_y + (end_y - start_y) * 0.5,
    );
    assert_eq!(
        chart.hit_test_drawing(ray.0, ray.1).map(|hit| hit.id),
        Some(id)
    );
    let frame = chart.build_frame();
    assert!(frame.panes[0].main.iter().any(|prim| matches!(
        prim,
        Prim::Polyline {
            style: aeris_charts_render::draw_list::LineStyle::Dashed,
            ..
        }
    )));
    assert!(chart.drawing_apply_options(id, r##"{"gann_fans":[],"gann_arcs":[{"value":0.5,"color":"#00ff00","visible":true,"style":"solid","fill_between":false,"label_visible":false}]}"##));
    assert!(chart.hit_test_drawing(ray.0, ray.1).is_none());
    let arc = (
        start_x + (end_x - start_x) * std::f64::consts::FRAC_PI_4.cos() * 0.5,
        start_y + (end_y - start_y) * std::f64::consts::FRAC_PI_4.sin() * 0.5,
    );
    assert_eq!(
        chart.hit_test_drawing(arc.0, arc.1).map(|hit| hit.id),
        Some(id)
    );
    assert!(!chart.drawing_apply_options(id, r#"{"gann_arcs":[{"value":2.0,"color":"","visible":true,"style":"solid","fill_between":false,"label_visible":false}]}"#));
    let state = chart.export_state_json().unwrap();
    let mut restored = settled_chart();
    restored.import_state_json(&state).unwrap();
    assert!(restored.drawing(id).unwrap().gann_fans.is_empty());
    assert_eq!(restored.drawing(id).unwrap().gann_arcs[0].value, 0.5);
    assert!(chart.drawing_apply_options(id, r##"{"fill_enabled":true,"gann_arcs":[{"value":0.25,"color":"","visible":true,"style":"solid","fill_between":false,"label_visible":false},{"value":0.5,"color":"","visible":true,"style":"solid","fill_between":true,"fill_color":"#44556655","label_visible":false}]}"##));
    assert!(
        chart.build_frame().panes[0]
            .main
            .iter()
            .any(|prim| matches!(prim, Prim::BandFill { .. }))
    );
}

#[test]
fn forecast_result_uses_source_highs_and_horizon() {
    let mut chart = settled_chart();
    let add = |chart: &mut ChartEngine, end_logical, target_price| {
        chart
            .add_drawing(
                DrawingKind::Forecast,
                0,
                vec![
                    DrawingPoint {
                        logical: 1.0,
                        price: 11.0,
                    },
                    DrawingPoint {
                        logical: end_logical,
                        price: target_price,
                    },
                ],
                None,
            )
            .unwrap()
    };
    let hit = add(&mut chart, 6.0, 13.0);
    let missed = add(&mut chart, 5.0, 13.0);
    let future = add(&mut chart, 20.0, 15.0);
    assert_eq!(
        chart.forecast_result(chart.drawing(hit).unwrap()),
        Some(true)
    );
    assert_eq!(
        chart.forecast_result(chart.drawing(missed).unwrap()),
        Some(false)
    );
    assert_eq!(chart.forecast_result(chart.drawing(future).unwrap()), None);
    let frame = chart.build_frame();
    let texts = frame.panes[0]
        .main
        .iter()
        .filter_map(|prim| match prim {
            Prim::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(texts.iter().any(|text| text.contains("target reached")));
    assert!(texts.iter().any(|text| text.contains("expired")));
}

#[test]
fn bars_pattern_freezes_source_and_moves_ghost_copy() {
    let mut chart = settled_chart();
    let anchors = vec![
        DrawingPoint {
            logical: 1.0,
            price: 12.0,
        },
        DrawingPoint {
            logical: 4.0,
            price: 11.0,
        },
        DrawingPoint {
            logical: 6.0,
            price: 20.0,
        },
    ];
    let id = chart
        .add_drawing(DrawingKind::BarsPattern, 0, anchors, None)
        .unwrap();
    let frozen = chart.drawing(id).unwrap().bars_pattern.clone();
    assert_eq!(frozen.len(), 4);
    let projected = frozen[0].project(chart.drawing(id).unwrap());
    assert_eq!(projected[3].logical, 6.0);
    assert_eq!(projected[3].price, 20.0);
    let frame = chart.build_frame();
    assert!(
        frame.panes[0]
            .main
            .iter()
            .any(|prim| matches!(prim, Prim::VLine { .. }))
    );

    let mut moved = chart.drawing(id).unwrap().points.clone();
    moved[2] = DrawingPoint {
        logical: 9.0,
        price: 30.0,
    };
    assert!(chart.drawing_set_points(id, &serde_json::to_string(&moved).unwrap()));
    assert_eq!(chart.drawing(id).unwrap().bars_pattern, frozen);
    assert_eq!(frozen[0].project(chart.drawing(id).unwrap())[3].price, 30.0);
    assert!(chart.drawing_apply_options(id, r#"{"bars_pattern_mirror_x":true,"bars_pattern_mirror_y":true,"bars_pattern_mode":"line_close"}"#));
    assert!(
        chart.build_frame().panes[0]
            .main
            .iter()
            .any(|prim| matches!(prim, Prim::Polyline { .. }))
    );
    let state = chart.export_state_json().unwrap();
    let mut restored = settled_chart();
    restored.import_state_json(&state).unwrap();
    assert_eq!(restored.drawing(id).unwrap().bars_pattern, frozen);
    assert_eq!(
        restored.drawing(id).unwrap().bars_pattern_mode,
        "line_close"
    );
    let payload = chart.copy_drawings_json(&[id]).unwrap();
    let mut destination = ChartEngine::new(800.0, 500.0, 1.0);
    let pasted = destination
        .paste_drawings_json(&payload, 0, 2.0, 0.0)
        .unwrap();
    assert_eq!(destination.drawing(pasted[0]).unwrap().bars_pattern, frozen);
    let sync = chart.drawing_sync_payload_json("source").unwrap();
    let mut peer = ChartEngine::new(800.0, 500.0, 1.0);
    assert!(peer.apply_drawing_sync_payload_json(&sync));
    assert_eq!(peer.drawing(id).unwrap().bars_pattern, frozen);
}

#[test]
fn regression_trend_tracks_source_closes_and_rebuilds_on_data_change() {
    let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
    let times = (0..10)
        .map(|index| (index * 3_600) as f64)
        .collect::<Vec<_>>();
    let values = (1..=10).map(f64::from).collect::<Vec<_>>();
    chart
        .set_series_data(0, &times, &values, &values, &values, &values)
        .unwrap();
    chart.time_scale.set_width(800.0);
    chart.fit_content();
    chart.build_frame();
    let id = chart
        .add_drawing(
            DrawingKind::RegressionTrend,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 5.0,
                },
                DrawingPoint {
                    logical: 7.0,
                    price: 5.0,
                },
            ],
            None,
        )
        .unwrap();
    assert_eq!(DrawingKind::from_u8(23), Some(DrawingKind::RegressionTrend));
    assert_eq!(
        DrawingKind::from_name("regression_trend"),
        Some(DrawingKind::RegressionTrend)
    );
    let derived = chart.regression_points(chart.drawing(id).unwrap()).unwrap();
    assert!((derived[0].price - 3.0).abs() < 1e-10);
    assert!((derived[1].price - 8.0).abs() < 1e-10);
    assert_eq!(derived[0].price, derived[2].price);
    let frame = chart.build_frame();
    assert!(
        frame.panes[0]
            .main
            .iter()
            .any(|prim| matches!(prim, Prim::BandFill { point_count: 2, .. }))
    );
    let center_start_y = |frame: &crate::ChartFrame| {
        let first = frame.panes[0]
            .main
            .iter()
            .filter_map(|prim| match prim {
                Prim::Polyline {
                    first_point,
                    point_count: 2,
                    color,
                    ..
                } if *color == primary() => Some(*first_point as usize),
                _ => None,
            })
            .next_back()
            .unwrap();
        f64::from(frame.panes[0].points[first][1])
    };
    let before_y = center_start_y(&frame);
    assert!((before_y - y_at(&chart, 3.0)).abs() < 1.0);

    assert!(!chart.drawing_apply_options(id, r#"{"regression_deviations":-1}"#));
    assert!(chart.drawing_apply_options(
        id,
        r#"{"regression_source_id":0,"regression_deviations":3}"#
    ));
    assert_eq!(chart.drawing(id).unwrap().regression_source_id, Some(0));
    let explicit_source_state = chart.export_state_json().unwrap();
    let mut explicit_source_restore = settled_chart();
    explicit_source_restore
        .import_state_json(&explicit_source_state)
        .unwrap();
    assert_eq!(
        explicit_source_restore
            .drawing(id)
            .unwrap()
            .regression_source_id,
        Some(0)
    );
    assert!(chart.drawing_apply_options(id, r#"{"regression_source_id":null}"#));
    assert_eq!(chart.drawing(id).unwrap().regression_source_id, None);

    let mut revised = values.clone();
    revised[5] += 4.0;
    chart
        .set_series_data(0, &times, &revised, &revised, &revised, &revised)
        .unwrap();
    let frame = chart.build_frame();
    assert_eq!(chart.frame_build_stats().drawing_rebuilds, 1);
    assert!(
        frame.panes[0]
            .main
            .iter()
            .any(|prim| matches!(prim, Prim::BandFill { point_count: 2, .. }))
    );
    let after = chart.regression_points(chart.drawing(id).unwrap()).unwrap();
    assert_ne!(after[0].price, derived[0].price);
    assert!(after[2].price > after[0].price);
    let after_y = center_start_y(&frame);
    assert_ne!(after_y, before_y);
    assert!((after_y - y_at(&chart, after[0].price)).abs() < 1.0);

    let saved = chart.export_state_json().unwrap();
    let mut restored = settled_chart();
    restored.import_state_json(&saved).unwrap();
    assert_eq!(restored.drawing(id).unwrap().regression_deviations, 3.0);
}

#[test]
fn fibonacci_retracement_levels_render_hit_edit_and_persist() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::FibonacciRetracement,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.0,
                },
                DrawingPoint {
                    logical: 7.0,
                    price: 13.0,
                },
            ],
            None,
        )
        .unwrap();
    assert_eq!(
        DrawingKind::from_u8(36),
        Some(DrawingKind::FibonacciRetracement)
    );
    assert_eq!(
        DrawingKind::from_name("fibonacci_retracement"),
        Some(DrawingKind::FibonacciRetracement)
    );
    assert_eq!(chart.drawing(id).unwrap().levels.len(), 7);
    let schema: serde_json::Value =
        serde_json::from_str(&chart.drawing_property_schema_json(id).unwrap()).unwrap();
    assert!(
        schema["properties"]
            .as_array()
            .unwrap()
            .iter()
            .any(|property| {
                property["name"] == "levels" && property["default"].as_array().unwrap().len() == 7
            })
    );
    let frame = chart.build_frame();
    assert_eq!(
        frame.panes[0]
            .main
            .iter()
            .filter(|prim| matches!(prim, Prim::HLine { color, .. } if *color == primary()))
            .count(),
        7
    );
    let x = (x_at(&chart, 2.0) + x_at(&chart, 7.0)) / 2.0;
    let y = y_at(&chart, 11.5);
    assert_eq!(chart.hit_test_drawing(x, y).map(|hit| hit.id), Some(id));

    let mut levels = chart.drawing(id).unwrap().levels.clone();
    levels[3].fill_between = true;
    levels[3].fill_color = Some("#11223344".to_string());
    levels[3].style = "dashed".to_string();
    assert!(chart.drawing_apply_options(id, &serde_json::json!({"levels": levels}).to_string()));
    let frame = chart.build_frame();
    assert!(frame.panes[0]
        .main
        .iter()
        .any(|prim| matches!(prim, Prim::Rect { color, .. } if *color == Color::parse_css("#11223344").unwrap())));
    let state = chart.export_state_json().unwrap();
    let mut restored = settled_chart();
    restored.import_state_json(&state).unwrap();
    assert_eq!(restored.drawing(id).unwrap().levels, levels);
}

#[test]
fn fibonacci_projection_and_channel_use_shared_level_contract() {
    let mut chart = settled_chart();
    let points = vec![
        DrawingPoint {
            logical: 2.0,
            price: 10.0,
        },
        DrawingPoint {
            logical: 5.0,
            price: 12.0,
        },
        DrawingPoint {
            logical: 6.0,
            price: 11.0,
        },
    ];
    for (kind, wire, name, levels) in [
        (
            DrawingKind::FibonacciExtension,
            37,
            "fibonacci_extension",
            6,
        ),
        (DrawingKind::FibonacciChannel, 38, "fibonacci_channel", 7),
    ] {
        assert_eq!(DrawingKind::from_u8(wire), Some(kind));
        assert_eq!(DrawingKind::from_name(name), Some(kind));
        assert_eq!(kind.anchor_count(), 3);
        let id = chart.add_drawing(kind, 0, points.clone(), None).unwrap();
        assert_eq!(chart.drawing(id).unwrap().levels.len(), levels);
        let frame = chart.build_frame();
        assert!(frame.panes[0].main.iter().any(|prim| {
            if kind == DrawingKind::FibonacciChannel {
                matches!(prim, Prim::Polyline { point_count: 2, .. })
            } else {
                matches!(prim, Prim::HLine { color, .. } if *color == primary())
            }
        }));
        assert!(chart.remove_drawing(id));
    }
}

#[test]
fn fibonacci_time_levels_project_render_hit_and_persist() {
    let mut chart = settled_chart();
    for (kind, wire, name, anchors, target) in [
        (
            DrawingKind::FibonacciTimeZones,
            39,
            "fibonacci_time_zones",
            vec![(2.0, 10.0), (3.0, 12.0)],
            7.0,
        ),
        (
            DrawingKind::FibonacciTrendTime,
            40,
            "fibonacci_trend_time",
            vec![(2.0, 10.0), (3.0, 12.0), (4.0, 11.0)],
            9.0,
        ),
    ] {
        assert_eq!(DrawingKind::from_u8(wire), Some(kind));
        assert_eq!(DrawingKind::from_name(name), Some(kind));
        let id = chart
            .add_drawing(
                kind,
                0,
                anchors
                    .into_iter()
                    .map(|(logical, price)| DrawingPoint { logical, price })
                    .collect(),
                None,
            )
            .unwrap();
        assert_eq!(chart.drawing(id).unwrap().levels.len(), 9);
        let schema: serde_json::Value =
            serde_json::from_str(&chart.drawing_property_schema_json(id).unwrap()).unwrap();
        assert!(
            schema["properties"]
                .as_array()
                .unwrap()
                .iter()
                .any(|property| {
                    property["name"] == "levels"
                        && property["default"].as_array().unwrap().len() == 9
                })
        );
        let mut levels = chart.drawing(id).unwrap().levels.clone();
        levels[4].fill_between = true;
        levels[4].fill_color = Some("#11223344".to_string());
        assert!(
            chart.drawing_apply_options(id, &serde_json::json!({"levels": levels}).to_string())
        );
        let frame = chart.build_frame();
        assert!(frame.panes[0].main.iter().any(|prim| {
            matches!(prim, Prim::VLine { x, color, .. } if *x == x_at(&chart, target).round() as i32 && *color == primary())
        }));
        assert!(frame.panes[0].main.iter().any(|prim| {
            matches!(prim, Prim::Rect { color, .. } if *color == Color::parse_css("#11223344").unwrap())
        }));
        assert_eq!(
            chart
                .hit_test_drawing(x_at(&chart, target), y_at(&chart, 11.5))
                .map(|hit| hit.id),
            Some(id)
        );
        let state = chart.export_state_json().unwrap();
        let mut restored = settled_chart();
        restored.import_state_json(&state).unwrap();
        assert_eq!(restored.drawing(id).unwrap().levels, levels);
        assert!(chart.remove_drawing(id));
    }
}

#[test]
fn fibonacci_speed_fan_uses_shared_levels_in_frame_and_hit_testing() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::FibonacciSpeedFan,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.0,
                },
                DrawingPoint {
                    logical: 6.0,
                    price: 14.0,
                },
            ],
            None,
        )
        .unwrap();
    assert_eq!(
        DrawingKind::from_u8(41),
        Some(DrawingKind::FibonacciSpeedFan)
    );
    assert_eq!(chart.drawing(id).unwrap().levels.len(), 7);
    let frame = chart.build_frame();
    assert!(frame.panes[0].main.iter().any(|prim| {
        matches!(prim, Prim::Polyline { point_count: 2, color, .. } if *color == primary())
    }));
    let x = (x_at(&chart, 2.0) + x_at(&chart, 6.0)) / 2.0;
    let y = y_at(&chart, 11.0);
    assert_eq!(chart.hit_test_drawing(x, y).map(|hit| hit.id), Some(id));
    let saved = chart.export_state_json().unwrap();
    let mut restored = settled_chart();
    restored.import_state_json(&saved).unwrap();
    assert_eq!(
        restored.drawing(id).unwrap().kind,
        DrawingKind::FibonacciSpeedFan
    );
}

#[test]
fn fibonacci_speed_arcs_render_hit_and_persist_levels() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::FibonacciSpeedArcs,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 11.0,
                },
                DrawingPoint {
                    logical: 6.0,
                    price: 11.0,
                },
            ],
            None,
        )
        .unwrap();
    assert_eq!(
        DrawingKind::from_u8(42),
        Some(DrawingKind::FibonacciSpeedArcs)
    );
    let mut levels = chart.drawing(id).unwrap().levels.clone();
    levels[4].fill_between = true;
    assert!(chart.drawing_apply_options(id, &serde_json::json!({"levels": levels}).to_string()));
    let frame = chart.build_frame();
    assert!(frame.panes[0].main.iter().any(|prim| {
        matches!(prim, Prim::Polyline { point_count, color, .. } if *point_count > 8 && *color == primary())
    }));
    assert!(frame.panes[0].main.iter().any(|prim| {
        matches!(
            prim,
            Prim::BandFill {
                point_count: 9..,
                ..
            }
        )
    }));
    assert_eq!(
        chart
            .hit_test_drawing(x_at(&chart, 4.0), y_at(&chart, 11.0))
            .map(|hit| hit.id),
        Some(id)
    );
    let saved = chart.export_state_json().unwrap();
    let mut restored = settled_chart();
    restored.import_state_json(&saved).unwrap();
    assert_eq!(restored.drawing(id).unwrap().levels, levels);

    assert!(chart.remove_drawing(id));
    let circle_id = chart
        .add_drawing(
            DrawingKind::FibonacciCircles,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 11.0,
                },
                DrawingPoint {
                    logical: 6.0,
                    price: 11.0,
                },
            ],
            None,
        )
        .unwrap();
    assert_eq!(
        DrawingKind::from_u8(43),
        Some(DrawingKind::FibonacciCircles)
    );
    let frame = chart.build_frame();
    assert!(frame.panes[0].main.iter().any(|prim| {
        matches!(prim, Prim::Polyline { point_count, color, .. } if *point_count > 8 && *color == primary())
    }));
    assert_eq!(
        chart
            .hit_test_drawing(x_at(&chart, 4.0), y_at(&chart, 11.0))
            .map(|hit| hit.id),
        Some(circle_id)
    );
}

#[test]
fn fibonacci_spiral_and_wedge_render_and_survive_state_round_trip() {
    let mut chart = settled_chart();
    for (kind, wire, anchors, count) in [
        (
            DrawingKind::FibonacciSpiral,
            44,
            vec![(2.0, 11.0), (6.0, 11.0)],
            97,
        ),
        (
            DrawingKind::FibonacciWedge,
            45,
            vec![(2.0, 10.0), (6.0, 14.0), (7.0, 12.0)],
            9,
        ),
    ] {
        assert_eq!(DrawingKind::from_u8(wire), Some(kind));
        let id = chart
            .add_drawing(
                kind,
                0,
                anchors
                    .into_iter()
                    .map(|(logical, price)| DrawingPoint { logical, price })
                    .collect(),
                None,
            )
            .unwrap();
        let frame = chart.build_frame();
        assert!(frame.panes[0].main.iter().any(|prim| {
            matches!(prim, Prim::Polyline { point_count, color, .. } if *point_count >= count && *color == primary())
        }));
        let saved = chart.export_state_json().unwrap();
        let mut restored = settled_chart();
        restored.import_state_json(&saved).unwrap();
        assert_eq!(restored.drawing(id).unwrap().kind, kind);
        assert!(chart.remove_drawing(id));
    }
}

#[test]
fn pitchfork_family_renders_editable_levels_and_persists() {
    let mut chart = settled_chart();
    for (kind, wire, level_count) in [
        (DrawingKind::AndrewsPitchfork, 46, 3),
        (DrawingKind::SchiffPitchfork, 47, 3),
        (DrawingKind::ModifiedSchiffPitchfork, 48, 3),
        (DrawingKind::InsidePitchfork, 49, 3),
        (DrawingKind::Pitchfan, 50, 5),
    ] {
        assert_eq!(DrawingKind::from_u8(wire), Some(kind));
        let id = chart
            .add_drawing(
                kind,
                0,
                [(2.0, 10.0), (4.0, 13.0), (6.0, 11.0)]
                    .into_iter()
                    .map(|(logical, price)| DrawingPoint { logical, price })
                    .collect(),
                None,
            )
            .unwrap();
        assert_eq!(chart.drawing(id).unwrap().levels.len(), level_count);
        let mut levels = chart.drawing(id).unwrap().levels.clone();
        levels[1].fill_between = true;
        assert!(
            chart.drawing_apply_options(id, &serde_json::json!({"levels": levels}).to_string())
        );
        let frame = chart.build_frame();
        assert!(frame.panes[0].main.iter().any(|prim| {
            matches!(prim, Prim::Polyline { point_count: 2, color, .. } if *color == primary())
        }));
        assert!(
            frame.panes[0]
                .main
                .iter()
                .any(|prim| { matches!(prim, Prim::BandFill { point_count: 2, .. }) })
        );
        if kind == DrawingKind::Pitchfan {
            assert_eq!(
                chart
                    .hit_test_drawing(x_at(&chart, 3.0), y_at(&chart, 11.5))
                    .map(|hit| hit.id),
                Some(id)
            );
        }
        let saved = chart.export_state_json().unwrap();
        let mut restored = settled_chart();
        restored.import_state_json(&saved).unwrap();
        assert_eq!(restored.drawing(id).unwrap().levels, levels);
        assert!(chart.remove_drawing(id));
    }
}

#[test]
fn pattern_and_elliott_paths_render_vertex_labels_hit_and_persist() {
    let mut chart = settled_chart();
    let kinds = [
        (DrawingKind::PatternXabcd, 51, 5, "X"),
        (DrawingKind::PatternCypher, 52, 5, "X"),
        (DrawingKind::PatternAbcd, 53, 4, "A"),
        (DrawingKind::PatternHeadShoulders, 54, 7, "LS"),
        (DrawingKind::PatternTriangle, 55, 5, "E"),
        (DrawingKind::PatternThreeDrives, 56, 6, "3"),
        (DrawingKind::ElliottImpulse, 57, 6, "5"),
        (DrawingKind::ElliottCorrection, 58, 4, "C"),
        (DrawingKind::ElliottTriangle, 59, 6, "E"),
        (DrawingKind::ElliottDoubleCombination, 60, 4, "Y"),
        (DrawingKind::ElliottTripleCombination, 61, 6, "Z"),
    ];
    for (kind, wire, count, label) in kinds {
        assert_eq!(DrawingKind::from_u8(wire), Some(kind));
        let id = chart
            .add_drawing(
                kind,
                0,
                (0..count)
                    .map(|index| DrawingPoint {
                        logical: 1.0 + index as f64,
                        price: if index % 2 == 0 { 11.0 } else { 13.0 },
                    })
                    .collect(),
                None,
            )
            .unwrap();
        let frame = chart.build_frame();
        let expected_label = if kind.is_elliott() {
            format!("{label} (minor)")
        } else {
            label.to_string()
        };
        assert!(frame.panes[0].main.iter().any(|prim| {
            matches!(prim, Prim::Polyline { point_count, .. } if *point_count == count as u32)
        }));
        assert!(
            frame.panes[0]
                .main
                .iter()
                .any(|prim| { matches!(prim, Prim::Text { text, .. } if text == &expected_label) })
        );
        if kind == DrawingKind::ElliottImpulse {
            let schema: serde_json::Value =
                serde_json::from_str(&chart.drawing_property_schema_json(id).unwrap()).unwrap();
            assert!(
                schema["properties"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|property| {
                        property["name"] == "wave_degree" && property["default"] == "minor"
                    })
            );
            assert!(!chart.drawing_apply_options(id, r#"{"wave_degree":"invalid"}"#));
            assert_eq!(chart.drawing(id).unwrap().wave_degree, "minor");
            assert!(chart.drawing_apply_options(id, r#"{"wave_degree":"primary"}"#));
            assert!(pane_texts(&mut chart).contains(&"5 (primary)".to_string()));
        }
        assert_eq!(
            chart
                .hit_test_drawing(
                    (x_at(&chart, 1.0) + x_at(&chart, 2.0)) / 2.0,
                    y_at(&chart, 12.0),
                )
                .map(|hit| hit.id),
            Some(id)
        );
        let saved = chart.export_state_json().unwrap();
        let mut restored = settled_chart();
        restored.import_state_json(&saved).unwrap();
        assert_eq!(restored.drawing(id).unwrap().kind, kind);
        if kind == DrawingKind::ElliottImpulse {
            assert_eq!(restored.drawing(id).unwrap().wave_degree, "primary");
        }
        assert!(chart.remove_drawing(id));
    }
}

#[test]
fn cycle_tools_render_visible_repetitions_hit_and_persist() {
    let mut chart = settled_chart();
    for (kind, wire) in [
        (DrawingKind::CyclicLines, 62),
        (DrawingKind::TimeCycles, 63),
        (DrawingKind::SineLine, 64),
    ] {
        assert_eq!(DrawingKind::from_u8(wire), Some(kind));
        let id = chart
            .add_drawing(
                kind,
                0,
                vec![
                    DrawingPoint {
                        logical: 2.0,
                        price: 11.0,
                    },
                    DrawingPoint {
                        logical: 4.0,
                        price: 13.0,
                    },
                ],
                None,
            )
            .unwrap();
        let frame = chart.build_frame();
        match kind {
            DrawingKind::SineLine => {
                assert!(frame.panes[0].main.iter().any(|prim| {
                    matches!(prim, Prim::Polyline { point_count, .. } if *point_count > 16)
                }));
                assert_eq!(
                    chart
                        .hit_test_drawing(x_at(&chart, 3.0), y_at(&chart, 12.41421356237))
                        .map(|hit| hit.id),
                    Some(id)
                );
            }
            DrawingKind::CyclicLines | DrawingKind::TimeCycles => {
                assert!(
                    frame.panes[0]
                        .main
                        .iter()
                        .any(|prim| matches!(prim, Prim::VLine { .. }))
                );
                assert_eq!(
                    chart
                        .hit_test_drawing(x_at(&chart, 6.0), y_at(&chart, 12.0))
                        .map(|hit| hit.id),
                    Some(id)
                );
                if kind == DrawingKind::TimeCycles {
                    assert!(
                        frame.panes[0]
                            .main
                            .iter()
                            .any(|prim| matches!(prim, Prim::Rect { .. }))
                    );
                }
            }
            _ => unreachable!(),
        }
        let saved = chart.export_state_json().unwrap();
        let mut restored = settled_chart();
        restored.import_state_json(&saved).unwrap();
        assert_eq!(restored.drawing(id).unwrap().kind, kind);
        assert!(chart.remove_drawing(id));
    }
}

#[test]
fn arrow_markers_and_flags_render_hit_and_persist() {
    let mut chart = settled_chart();
    for (kind, wire) in [
        (DrawingKind::ArrowMarkerUp, 65),
        (DrawingKind::ArrowMarkerDown, 66),
        (DrawingKind::ArrowMarkerLeft, 67),
        (DrawingKind::ArrowMarkerRight, 68),
        (DrawingKind::FlagMark, 69),
    ] {
        assert_eq!(DrawingKind::from_u8(wire), Some(kind));
        let anchors = vec![DrawingPoint {
            logical: 2.0,
            price: 10.0,
        }];
        let id = chart.add_drawing(kind, 0, anchors, None).unwrap();
        let frame = chart.build_frame();
        // Arrow markers paint their built-in arrow icon; flags a pennant.
        assert!(frame.panes[0].main.iter().any(|prim| match prim {
            Prim::Image { .. } => kind.has_icon_size(),
            Prim::Triangle { color, .. } if !kind.has_icon_size() => *color == primary(),
            _ => false,
        }));
        assert_eq!(
            chart
                .hit_test_drawing(x_at(&chart, 2.0), y_at(&chart, 10.0))
                .map(|hit| hit.id),
            Some(id)
        );
        let saved = chart.export_state_json().unwrap();
        let mut restored = settled_chart();
        restored.import_state_json(&saved).unwrap();
        assert_eq!(restored.drawing(id).unwrap().kind, kind);
        assert!(chart.remove_drawing(id));
    }
}

/// The annotation box (the first rounded rect larger than a handle) as
/// `([left, top, width, height], radii, fill, border_width)`.
fn annotation_box(frame: &crate::ChartFrame) -> ([f64; 4], [f32; 4], Color, f32) {
    frame.panes[0]
        .main
        .iter()
        .find_map(|prim| match *prim {
            Prim::RoundRect {
                x,
                y,
                w,
                h,
                radii,
                fill,
                border_width,
                ..
            } if w > 12.0 => Some((
                [f64::from(x), f64::from(y), f64::from(w), f64::from(h)],
                radii,
                fill,
                border_width,
            )),
            _ => None,
        })
        .expect("an annotation box")
}

/// The text run painted inside the annotation box: `(text, x, y, color)`.
fn annotation_text(frame: &crate::ChartFrame, rect: [f64; 4]) -> (String, f64, f64, Color) {
    frame.panes[0]
        .main
        .iter()
        .find_map(|prim| match prim {
            Prim::Text {
                text, x, y, color, ..
            } if f64::from(*x) > rect[0]
                && f64::from(*x) < rect[0] + rect[2]
                && f64::from(*y) > rect[1]
                && f64::from(*y) < rect[1] + rect[3] =>
            {
                Some((text.clone(), f64::from(*x), f64::from(*y), *color))
            }
            _ => None,
        })
        .expect("text inside the annotation box")
}

/// Whether a 2-point polyline joins `a` and `b` (either direction) within a pixel.
fn has_segment(frame: &crate::ChartFrame, a: (f64, f64), b: (f64, f64)) -> bool {
    let pane = &frame.panes[0];
    let near =
        |p: [f32; 2], q: (f64, f64)| (f64::from(p[0]) - q.0).hypot(f64::from(p[1]) - q.1) < 1.0;
    pane.main.iter().any(|prim| match *prim {
        Prim::Polyline {
            first_point,
            point_count: 2,
            ..
        } => {
            let s = &pane.points[first_point as usize..first_point as usize + 2];
            (near(s[0], a) && near(s[1], b)) || (near(s[0], b) && near(s[1], a))
        }
        _ => false,
    })
}

#[test]
fn box_annotations_follow_their_reference_layouts() {
    let near = |a: f64, b: f64| (a - b).abs() <= 1.0;
    for (kind, wire) in [
        (DrawingKind::Note, 71),
        (DrawingKind::Comment, 72),
        (DrawingKind::Callout, 73),
        (DrawingKind::PriceNote, 74),
    ] {
        assert_eq!(DrawingKind::from_u8(wire), Some(kind));
        let mut chart = settled_chart();
        let points = match kind {
            DrawingKind::Comment => vec![point(4.0, 11.0)],
            DrawingKind::PriceNote => vec![point(4.0, 12.0), point(4.0, 10.5)],
            _ => vec![point(2.0, 10.5), point(5.0, 12.0)],
        };
        let px = points
            .iter()
            .map(|p| (x_at(&chart, p.logical), y_at(&chart, p.price)))
            .collect::<Vec<_>>();
        let text = (kind != DrawingKind::PriceNote).then_some(r#"{"text":"Read this"}"#);
        let id = chart.add_drawing(kind, 0, points, text).unwrap();
        assert_eq!(
            chart.drawing_requests_text_edit(id),
            kind != DrawingKind::PriceNote,
            "{kind:?}"
        );
        chart.set_selected_drawing(Some(id));
        let frame = chart.build_frame();
        let (rect, radii, fill, border) = annotation_box(&frame);
        let [left, top, width, height] = rect;
        let (label, text_x, _, ink) = annotation_text(&frame, rect);
        let handles = painted_handles(&frame);
        match kind {
            // The box hangs from its anchor at the top center, led from the pinned point.
            DrawingKind::Note => {
                assert!(
                    near(left + width / 2.0, px[1].0) && near(top, px[1].1),
                    "{rect:?}"
                );
                assert!(has_segment(&frame, px[0], px[1]));
                assert_eq!(handles.len(), 2);
                assert_eq!(border, 0.0);
            }
            // A speech bubble whose square bottom-left corner is the anchor.
            DrawingKind::Comment => {
                assert!(
                    near(left, px[0].0) && near(top + height, px[0].1),
                    "{rect:?}"
                );
                assert_eq!(radii[3], 0.0);
                assert!(
                    radii[..3]
                        .iter()
                        .all(|&r| (f64::from(r) - height / 2.0).abs() <= 1.0)
                );
                assert_eq!(fill, primary());
                assert_eq!(ink, primary().contrast_text());
                assert_eq!(handles.len(), 1);
            }
            // The box sits on its second anchor and its tail reaches the tip as one shape: an
            // opaque fill (box plus a tail tucked into it) and one closed 2 px outline that
            // runs around both, through the tip. The tip is the only handle.
            DrawingKind::Callout => {
                assert!(
                    near(left, px[1].0) && near(top + height, px[1].1),
                    "{rect:?}"
                );
                assert_eq!(border, 0.0, "the outline, not the box, carries the border");
                assert_eq!(fill.a(), 255, "an opaque fill never doubles alpha");
                assert!(frame.panes[0].main.iter().any(|prim| matches!(
                    prim,
                    Prim::Triangle { a, color, .. }
                        if near(f64::from(a[0]), px[0].0)
                            && near(f64::from(a[1]), px[0].1)
                            && *color == fill
                )));
                let pane = &frame.panes[0];
                let outline = pane
                    .main
                    .iter()
                    .find_map(|prim| match *prim {
                        Prim::Polyline {
                            first_point,
                            point_count,
                            width,
                            color,
                            ..
                        } if point_count > 8 && width == 2.0 && color == primary() => Some(
                            &pane.points
                                [first_point as usize..(first_point + point_count) as usize],
                        ),
                        _ => None,
                    })
                    .expect("one closed callout outline");
                assert_eq!(outline.first(), outline.last(), "the outline closes");
                assert!(
                    outline
                        .iter()
                        .any(|p| near(f64::from(p[0]), px[0].0) && near(f64::from(p[1]), px[0].1)),
                    "the outline runs through the tip"
                );
                assert_eq!(handles.len(), 1);
                assert!(near(handles[0].0, px[0].0) && near(handles[0].1, px[0].1));
            }
            // The price tag sits on its first anchor above the line to the second.
            DrawingKind::PriceNote => {
                assert!(near(left + width / 2.0, px[0].0) && near(top + height, px[0].1));
                assert!(has_segment(&frame, px[0], px[1]));
                assert_eq!(fill, primary());
                assert_eq!(
                    label,
                    chart.format_drawing_price(chart.drawing(id).unwrap(), 12.0)
                );
                assert_eq!(handles.len(), 2);
            }
            _ => unreachable!(),
        }
        if kind != DrawingKind::PriceNote {
            assert_eq!(label, "Read this");
            // The editor types at the painted run's start.
            assert!(chart.begin_drawing_text_edit(id, false));
            let editor = chart.drawing_text_edit_layout().unwrap();
            assert!(
                (editor.left_edge - text_x).abs() < 1e-3,
                "{kind:?}: editor {} vs painted {text_x}",
                editor.left_edge
            );
            assert!(chart.cancel_drawing_text_edit());
        }
        // The box is a grab area.
        assert_eq!(
            chart
                .hit_test_drawing(left + width / 2.0, top + height / 2.0)
                .map(|hit| hit.id),
            Some(id),
            "{kind:?}"
        );
        let saved = chart.export_state_json().unwrap();
        let mut restored = settled_chart();
        restored.import_state_json(&saved).unwrap();
        assert_eq!(
            restored.drawing(id).unwrap().text,
            chart.drawing(id).unwrap().text
        );
    }

    // An empty box shows the muted placeholder while its text is typed.
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::Note,
            0,
            vec![point(2.0, 10.5), point(5.0, 12.0)],
            None,
        )
        .unwrap();
    let frame = chart.build_frame();
    let (rect, ..) = annotation_box(&frame);
    assert_eq!(annotation_text(&frame, rect).0, "Add text");
    // A note saved before notes gained their pinned point still loads and paints its box.
    assert!(chart.remove_drawing(id));
    chart
        .add_drawing(DrawingKind::Note, 0, vec![point(4.0, 11.0)], None)
        .unwrap();
    annotation_box(&chart.build_frame());
}

#[test]
fn signpost_drops_from_one_click_with_a_vertical_post_and_square_handle() {
    let mut chart = settled_chart();
    assert!(chart.drawing_create_begin(DrawingKind::Signpost, None));
    let (x, y) = (x_at(&chart, 4.0), y_at(&chart, 10.5));
    let id = chart.drawing_create_click(x, y, DrawingModifiers::default());
    assert!(id > 0, "one click places the signpost");
    let id = id as DrawingId;
    assert!(chart.drawing_requests_text_edit(id));
    let points = chart.drawing(id).unwrap().points.clone();
    assert_eq!(points.len(), 2);
    assert_eq!(points[0].logical, points[1].logical, "the post is vertical");
    let top = y_at(&chart, points[1].price);
    assert!(
        (y - top - 96.0).abs() < 1.0,
        "the box sits 96 px above the bar"
    );

    chart.set_selected_drawing(Some(id));
    let frame = chart.build_frame();
    let (rect, ..) = annotation_box(&frame);
    let [left, box_top, width, height] = rect;
    assert!((left + width / 2.0 - x).abs() <= 1.0 && (box_top - top).abs() <= 1.0);
    // The post drops from the box to the bar.
    assert!(has_segment(&frame, (x, box_top + height), (x, y)));
    let handles = painted_handles(&frame);
    assert_eq!(handles.len(), 1, "only the post top is a handle");
    assert!(handles[0].2, "and it is square");
    assert!((handles[0].0 - x).abs() <= 1.0 && (handles[0].1 - top).abs() <= 1.0);
    // Dragging the top keeps the post vertical.
    assert!(chart.drawing_drag_start_at(x, top));
    chart.drawing_drag_to(
        x + 3.0 * chart.bar_spacing(),
        top - 40.0,
        DrawingModifiers::default(),
    );
    chart.drawing_drag_end();
    let moved = chart.drawing(id).unwrap().points.clone();
    assert_eq!(moved[1].logical, moved[0].logical);
    assert!(y_at(&chart, moved[1].price) < top - 30.0);
}

#[test]
fn arrow_line_ends_in_the_path_tools_open_chevron() {
    let mut chart = settled_chart();
    let (a, b) = ((2.0, 10.5), (6.0, 12.0));
    let id = chart
        .add_drawing(
            DrawingKind::ArrowLine,
            0,
            vec![point(a.0, a.1), point(b.0, b.1)],
            None,
        )
        .unwrap();
    let frame = chart.build_frame();
    let start = (x_at(&chart, a.0), y_at(&chart, a.1));
    let end = (x_at(&chart, b.0), y_at(&chart, b.1));
    let width = chart.drawing(id).unwrap().width;
    assert_eq!(width, 2.0);
    let expected = crate::drawings::path_arrow_points(&[start, end], width, 1.0).unwrap();
    let pane = &frame.panes[0];
    assert!(pane.main.iter().any(|prim| {
        match *prim {
            Prim::Polyline {
                first_point,
                point_count: 3,
                ..
            } => pane.points[first_point as usize..first_point as usize + 3]
                .iter()
                .zip(expected)
                .all(|(p, q)| (f64::from(p[0]) - q.0).hypot(f64::from(p[1]) - q.1) < 1e-3),
            _ => false,
        }
    }));
    assert!(
        !pane
            .main
            .iter()
            .any(|prim| matches!(prim, Prim::Triangle { .. })),
        "no filled arrowhead"
    );
}

#[test]
fn price_label_bubble_paints_and_hits_at_its_anchor() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::PriceLabel,
            0,
            vec![DrawingPoint {
                logical: 3.0,
                price: 11.0,
            }],
            Some(r#"{"text":"Entry"}"#),
        )
        .unwrap();
    assert_eq!(DrawingKind::from_u8(75), Some(DrawingKind::PriceLabel));
    let frame = chart.build_frame();
    assert!(
        frame.panes[0]
            .main
            .iter()
            .any(|prim| matches!(prim, Prim::Text { text, .. } if text == "Entry"))
    );
    assert!(
        !frame.panes[0]
            .main
            .iter()
            .any(|prim| matches!(prim, Prim::HLine { color, .. } if *color == primary()))
    );
    let (x, y) = (x_at(&chart, 3.0), y_at(&chart, 11.0));
    // The bubble's text sits above-right of the anchor and its tail ends on the anchor.
    let text_y = frame.panes[0]
        .main
        .iter()
        .find_map(|prim| match prim {
            Prim::Text { text, x: tx, y, .. } if text == "Entry" => Some((*tx, *y)),
            _ => None,
        })
        .unwrap();
    assert!(f64::from(text_y.0) > x && f64::from(text_y.1) < y);
    assert!(frame.panes[0].main.iter().any(|prim| matches!(
        prim,
        Prim::Triangle { a, .. } if (f64::from(a[0]) - x).abs() < 1e-3 && (f64::from(a[1]) - y).abs() < 1e-3
    )));
    for probe in [(x + 4.0, y - 2.0), (x + 4.0, f64::from(text_y.1))] {
        assert_eq!(
            chart.hit_test_drawing(probe.0, probe.1).map(|hit| hit.id),
            Some(id),
            "{probe:?}"
        );
    }
    assert!(chart.hit_test_drawing(chart.pane_w - 5.0, y).is_none());
    assert!(chart.hit_test_drawing(x + 4.0, y + 12.0).is_none());
    let saved = chart.export_state_json().unwrap();
    let mut restored = settled_chart();
    restored.import_state_json(&saved).unwrap();
    assert_eq!(restored.drawing(id).unwrap().text, "Entry");
}

#[test]
fn anchored_text_stays_at_screen_position_and_drag_history_restores_it() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::AnchoredText,
            0,
            vec![DrawingPoint {
                logical: 3.0,
                price: 11.0,
            }],
            Some(r#"{"text":"Pinned"}"#),
        )
        .unwrap();
    assert_eq!(DrawingKind::from_u8(76), Some(DrawingKind::AnchoredText));
    let original = chart.drawing(id).unwrap().clone();
    let original_px = chart.drawing_px(&original).unwrap()[0];
    let frame_label = |chart: &mut ChartEngine| {
        chart.build_frame().panes[0]
            .main
            .iter()
            .find_map(|prim| match prim {
                Prim::Text { text, x, y, .. } if text == "Pinned" => Some((*x, *y)),
                _ => None,
            })
            .unwrap()
    };
    let original_label = frame_label(&mut chart);
    assert!((original_px.0 - x_at(&chart, 3.0)).abs() < 1e-6);
    assert!((original_px.1 - y_at(&chart, 11.0)).abs() < 1e-6);
    chart.time_scale.set_bar_spacing(30.0);
    chart.autoscale_visible();
    let fixed_px = chart.drawing_px(chart.drawing(id).unwrap()).unwrap()[0];
    assert_eq!(frame_label(&mut chart), original_label);
    assert!((fixed_px.0 - original_px.0).abs() < 1e-6);
    assert!((fixed_px.1 - original_px.1).abs() < 1e-6);
    assert!(chart.drawing_drag_start_at(fixed_px.0, fixed_px.1));
    chart.drawing_drag_to(
        fixed_px.0 + 24.0,
        fixed_px.1 + 16.0,
        DrawingModifiers::default(),
    );
    chart.drawing_drag_end();
    let moved = chart.drawing_px(chart.drawing(id).unwrap()).unwrap()[0];
    assert!((moved.0 - fixed_px.0 - 24.0).abs() < 1e-6);
    assert!((moved.1 - fixed_px.1 - 16.0).abs() < 1e-6);
    let saved = chart.export_state_json().unwrap();
    let mut restored = settled_chart();
    restored.import_state_json(&saved).unwrap();
    assert_eq!(
        (
            restored.drawing(id).unwrap().screen_x,
            restored.drawing(id).unwrap().screen_y
        ),
        (
            chart.drawing(id).unwrap().screen_x,
            chart.drawing(id).unwrap().screen_y
        )
    );
    assert!(chart.undo());
    assert_eq!(chart.drawing(id).unwrap().screen_x, original.screen_x);
    assert_eq!(chart.drawing(id).unwrap().screen_y, original.screen_y);
    assert!(chart.redo());
    assert_eq!(
        chart.drawing_px(chart.drawing(id).unwrap()).unwrap()[0],
        moved
    );
    assert!(!chart.drawing_apply_options(id, r#"{"screen_x":1.1}"#));
    let schema: serde_json::Value =
        serde_json::from_str(&chart.drawing_property_schema_json(id).unwrap()).unwrap();
    assert!(
        schema["properties"]
            .as_array()
            .unwrap()
            .iter()
            .any(|property| {
                property["name"] == "screen_x" && property["min"] == 0.0 && property["max"] == 1.0
            })
    );
    assert!(chart.drawing_apply_options(id, r#"{"screen_x":0.25,"screen_y":0.75}"#));
    let position = chart.drawing_px(chart.drawing(id).unwrap()).unwrap()[0];
    assert!((position.0 - chart.pane_w * 0.25).abs() < 1e-6);
    assert!((position.1 - chart.panes[0].top - chart.panes[0].height * 0.75).abs() < 1e-6);
    let new_points = vec![DrawingPoint {
        logical: 4.0,
        price: 12.0,
    }];
    assert!(chart.drawing_set_points(id, &serde_json::to_string(&new_points).unwrap()));
    let position = chart.drawing_px(chart.drawing(id).unwrap()).unwrap()[0];
    assert!((position.0 - x_at(&chart, 4.0)).abs() < 1e-6);
    assert!((position.1 - y_at(&chart, 12.0)).abs() < 1e-6);
}

#[test]
fn date_price_range_pulled_down_places_on_slots_and_ticks_and_reads_negative() {
    let mut chart = settled_chart();
    chart
        .set_instrument_metadata(crate::InstrumentMetadata {
            tick_size: Some(0.25),
            ..Default::default()
        })
        .unwrap();
    let spacing = x_at(&chart, 3.0) - x_at(&chart, 2.0);
    assert!(chart.set_drawing_tool(Some(DrawingKind::DatePriceRange), None, None));
    let first = chart.drawing_tool_activate(
        x_at(&chart, 2.0) + spacing * 0.3,
        y_at(&chart, 12.1),
        DrawingModifiers::default(),
    );
    assert!(first.consumed && first.created.is_none());
    chart.drawing_tool_pointer_move(
        x_at(&chart, 7.0) - spacing * 0.3,
        y_at(&chart, 10.6),
        DrawingModifiers::default(),
        false,
    );
    // The live preview already shows the final statistics.
    let falling = "\u{2212}1.50 (\u{2212}12.50%) \u{2212}6".to_string();
    assert!(pane_texts(&mut chart).contains(&falling));
    let id = chart
        .drawing_tool_activate(
            x_at(&chart, 7.0) - spacing * 0.3,
            y_at(&chart, 10.6),
            DrawingModifiers::default(),
        )
        .created
        .unwrap();
    let points = chart.drawing(id).unwrap().points.clone();
    assert_eq!(
        points,
        vec![
            DrawingPoint {
                logical: 2.0,
                price: 12.0
            },
            DrawingPoint {
                logical: 7.0,
                price: 10.5
            },
        ]
    );
    let texts = pane_texts(&mut chart);
    assert!(texts.contains(&falling), "{texts:?}");
    assert!(texts.contains(&"5 bars, 5h".to_string()));
    assert!(has_fill(&mut chart, market_down()));
    assert!(!has_fill(&mut chart, primary()));

    // Both arrows end in a chevron and the label sits below the falling end level.
    let frame = chart.build_frame();
    let chevrons = frame.panes[0]
        .main
        .iter()
        .filter(|prim| {
            matches!(prim, Prim::Polyline { point_count: 3, color, .. }
                if *color == market_down())
        })
        .count();
    assert_eq!(chevrons, 2);
    let end_y = y_at(&chart, 10.5);
    assert!(frame.panes[0].main.iter().any(|prim| matches!(prim,
        Prim::Text { text, y, .. } if text == "5 bars, 5h" && f64::from(*y) > end_y)));
}

#[test]
fn measure_direction_follows_the_pull_for_every_tool() {
    let mut chart = settled_chart();
    // Pulled up: positive, drawing color, label above the end level.
    let up = add_measure(
        &mut chart,
        DrawingKind::PriceRange,
        (2.0, 10.0),
        (6.0, 12.5),
    );
    let rising = "2.50 (25.00%) 250".to_string();
    let texts = pane_texts(&mut chart);
    assert!(texts.contains(&rising), "{texts:?}");
    assert!(has_fill(&mut chart, primary()));
    let frame = chart.build_frame();
    let main = &frame.panes[0].main;
    let end_y = y_at(&chart, 12.5);
    assert!(main.iter().any(|prim| matches!(prim,
        Prim::Text { text, y, .. } if *text == rising && f64::from(*y) < end_y)));
    // The price tool frames its two levels with horizontal rules only.
    assert_eq!(
        main.iter()
            .filter(|prim| matches!(prim, Prim::HLine { color, .. } if *color == primary()))
            .count(),
        2
    );
    assert!(chart.remove_drawing(up));

    // Date range pulled backward in time: negative bars and elapsed time, vertical rules.
    add_measure(&mut chart, DrawingKind::DateRange, (7.0, 11.0), (4.0, 12.0));
    let texts = pane_texts(&mut chart);
    assert!(
        texts.contains(&"\u{2212}3 bars, \u{2212}3h".to_string()),
        "{texts:?}"
    );
    assert!(has_fill(&mut chart, market_down()));
    let frame = chart.build_frame();
    assert_eq!(
        frame.panes[0]
            .main
            .iter()
            .filter(|prim| matches!(prim, Prim::VLine { color, .. } if *color == market_down()))
            .count(),
        2
    );
}

#[test]
fn measure_body_hits_inside_its_area_and_selection_exposes_both_anchors() {
    let mut chart = settled_chart();
    let id = add_measure(
        &mut chart,
        DrawingKind::DatePriceRange,
        (2.0, 10.5),
        (7.0, 12.5),
    );
    let spacing = x_at(&chart, 3.0) - x_at(&chart, 2.0);
    let inside = (x_at(&chart, 4.0) + spacing * 0.5, y_at(&chart, 11.5));
    let hit = chart.hit_test_drawing(inside.0, inside.1).unwrap();
    assert_eq!((hit.id, hit.part), (id, DrawingDragPart::Body));
    assert!(
        chart
            .hit_test_drawing(x_at(&chart, 8.0) + spacing * 0.5, y_at(&chart, 11.5))
            .is_none()
    );
    chart.set_selected_drawing(Some(id));
    let end = chart
        .hit_test_drawing(x_at(&chart, 7.0), y_at(&chart, 12.5))
        .unwrap();
    assert_eq!(end.part, DrawingDragPart::Anchor(1));

    // Anchor drags stay on whole bars and price ticks (scale min_move 0.01 here).
    assert!(chart.drawing_drag_start_at(x_at(&chart, 7.0), y_at(&chart, 12.5)));
    chart.drawing_drag_to(
        x_at(&chart, 8.0) + spacing * 0.2,
        y_at(&chart, 12.0) + 0.37,
        DrawingModifiers::default(),
    );
    chart.drawing_drag_end();
    let end = chart.drawing(id).unwrap().points[1];
    assert_eq!(end.logical, 8.0);
    assert!((end.price * 100.0 - (end.price * 100.0).round()).abs() < 1e-6);
}

#[test]
fn measure_persists_and_its_axis_views_follow_selection() {
    let mut chart = settled_chart();
    let id = add_measure(
        &mut chart,
        DrawingKind::DatePriceRange,
        (2.0, 12.0),
        (6.0, 10.0),
    );
    chart.axis_w = 80.0;
    chart.build_frame();
    let tags = |chart: &mut ChartEngine| {
        chart
            .build_axis_frame(
                80.0,
                |text, _bold| text.len() as f64 * 7.0,
                |text, _bold| text.len() as f64 * 6.0,
            )
            .labels
            .into_iter()
            .filter(|label| {
                label
                    .background
                    .is_some_and(|background| background.4 == market_down())
            })
            .count()
    };
    assert_eq!(tags(&mut chart), 0);
    chart.set_selected_drawing(Some(id));
    // Two price tags plus two time tags in the measured (falling) color.
    assert_eq!(tags(&mut chart), 4);

    assert!(chart.drawing_apply_options(id, r#"{"fill_enabled":false}"#));
    let saved = chart.export_state_json().unwrap();
    assert!(saved.contains("\"date_price_range\""));
    let mut restored = settled_chart();
    restored.import_state_json(&saved).unwrap();
    let drawing = restored.drawing(id).unwrap();
    assert_eq!(drawing.kind, DrawingKind::DatePriceRange);
    assert_eq!(drawing.points, chart.drawing(id).unwrap().points);
    assert!(!drawing.fill_enabled);
}

#[test]
fn shift_measure_drag_freezes_on_release_and_the_next_press_dismisses_it() {
    let mut chart = settled_chart();
    let start = (x_at(&chart, 3.0), y_at(&chart, 11.0));
    let end = (x_at(&chart, 6.0), y_at(&chart, 12.5));
    let none = DrawingModifiers::default();
    // Without Shift (or an existing measure) the press belongs to the host's other gestures.
    assert!(!chart.measure_pointer_down(start.0, start.1, false, none));
    assert!(chart.measure_pointer_down(start.0, start.1, true, none));
    assert!(chart.measure_following());
    assert!(chart.measure_pointer_move(end.0, end.1, none));
    assert!(chart.measure_pointer_up(end.0, end.1, none));
    assert!(chart.measure_active() && !chart.measure_following());
    assert_eq!(
        chart.measure_points().unwrap(),
        [
            DrawingPoint {
                logical: 3.0,
                price: 11.0
            },
            DrawingPoint {
                logical: 6.0,
                price: 12.5
            },
        ]
    );
    // Frozen: moves no longer change it.
    assert!(!chart.measure_pointer_move(start.0, start.1, none));
    let texts = pane_texts(&mut chart);
    assert!(
        texts.contains(&"1.50 (13.64%) 150".to_string()),
        "{texts:?}"
    );
    assert!(texts.contains(&"3 bars, 3h".to_string()));
    assert!(has_fill(&mut chart, primary()));
    // Transient: never a drawing, history entry, or persisted object.
    assert!(chart.drawings().is_empty());
    assert!(!chart.can_undo());
    assert!(
        !chart
            .export_state_json()
            .unwrap()
            .contains("date_price_range")
    );

    assert!(chart.measure_pointer_down(end.0, end.1, false, none));
    assert!(!chart.measure_active());
    assert!(!pane_texts(&mut chart).contains(&"3 bars, 3h".to_string()));
}

#[test]
fn shift_measure_click_move_click_and_cancellation() {
    let mut chart = settled_chart();
    let none = DrawingModifiers::default();
    let start = (x_at(&chart, 6.0), y_at(&chart, 12.0));
    assert!(chart.measure_pointer_down(start.0, start.1, true, none));
    // A release inside the click slop keeps following until the next press.
    assert!(!chart.measure_pointer_up(start.0 + 2.0, start.1 + 1.0, none));
    assert!(chart.measure_following());
    assert!(chart.measure_pointer_move(x_at(&chart, 2.0), y_at(&chart, 10.0), none));
    assert!(chart.measure_pointer_down(x_at(&chart, 2.0), y_at(&chart, 10.0), false, none));
    assert!(!chart.measure_following());
    assert!(!chart.measure_pointer_up(x_at(&chart, 2.0), y_at(&chart, 10.0), none));
    let texts = pane_texts(&mut chart);
    assert!(
        texts.contains(&"\u{2212}2.00 (\u{2212}16.67%) \u{2212}200".to_string()),
        "{texts:?}"
    );
    assert!(texts.contains(&"\u{2212}4 bars, \u{2212}4h".to_string()));
    assert!(has_fill(&mut chart, market_down()));

    // A pointer beyond the pane clamps into it instead of dropping the measure.
    assert!(chart.cancel_measure());
    assert!(chart.measure_pointer_down(start.0, start.1, true, none));
    chart.measure_pointer_move(start.0, -500.0, none);
    let top_price = chart.measure_points().unwrap()[1].price;
    assert!(top_price.is_finite() && top_price > 12.0);

    // Escape (the drawing-tool cancel) dismisses it; arming a tool replaces it and owns presses.
    chart.cancel_drawing_tool();
    assert!(!chart.measure_active());
    assert!(chart.measure_pointer_down(start.0, start.1, true, none));
    assert!(chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None));
    assert!(!chart.measure_active());
    assert!(!chart.measure_pointer_down(start.0, start.1, true, none));
}

#[test]
fn measure_elapsed_time_tracks_display_time_projection_changes() {
    let mut chart = settled_chart();
    add_measure(
        &mut chart,
        DrawingKind::DateRange,
        (6.0, 11.0),
        (12.0, 11.0),
    );
    // Slot 12 is beyond canonical data: without a projection only the bar count is known.
    assert!(pane_texts(&mut chart).contains(&"6 bars".to_string()));
    assert!(chart.set_future_time_projection(Some(3600), 10));
    let texts = pane_texts(&mut chart);
    assert!(texts.contains(&"6 bars, 6h".to_string()), "{texts:?}");
}

#[test]
fn measure_label_keeps_an_offscreen_area_in_the_viewport_candidates() {
    let mut chart = settled_chart();
    // More than 20 drawings switches frame construction to indexed viewport culling.
    for index in 0..24 {
        add_measure(
            &mut chart,
            DrawingKind::PriceRange,
            (1.0 + index as f64 * 0.1, 10.5),
            (2.0, 11.0),
        );
    }
    // The area ends 30 px above the pane — beyond the touch hit padding — while its
    // ~34 px label below that end still reaches into the pane.
    let above = chart.series_coordinate_to_price(0, -90.0).unwrap();
    let edge = chart.series_coordinate_to_price(0, -30.0).unwrap();
    // A fall that ends just above the pane: its label paints below the end, inside the pane.
    add_measure(
        &mut chart,
        DrawingKind::PriceRange,
        (4.0, above),
        (6.0, edge),
    );
    let falling = pane_texts(&mut chart)
        .into_iter()
        .filter(|text| text.starts_with('\u{2212}'))
        .count();
    assert_eq!(falling, 1);
}

#[test]
fn drawing_price_labels_follow_the_selected_scale_precision() {
    let mut chart = settled_chart();
    assert!(chart.set_price_format_for_scale(0, PriceScaleTarget::Right, 0, 1.0));
    let point = |logical: f64, price: f64| DrawingPoint { logical, price };
    chart
        .add_drawing(
            DrawingKind::FibonacciRetracement,
            0,
            vec![point(1.0, 10.0), point(8.0, 13.0)],
            Some(r#"{"level_show_prices":true,"level_show_values":false,"level_show_percents":false}"#),
        )
        .unwrap();
    chart
        .add_drawing(DrawingKind::PriceLabel, 0, vec![point(3.0, 11.4)], None)
        .unwrap();
    chart
        .add_drawing(
            DrawingKind::TrendLine,
            0,
            vec![point(2.0, 10.5), point(7.0, 12.5)],
            Some(
                r#"{"labels":[{"metric":"price","visible":true,"position":"above"},{"metric":"price_change","visible":true,"position":"below"}]}"#,
            ),
        )
        .unwrap();
    let frame = chart.build_frame();
    let texts: Vec<String> = frame.panes[0]
        .main
        .iter()
        .filter_map(|prim| match prim {
            Prim::Text { text, .. } | Prim::RotatedText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    for expected in ["13", "10", "11", "2"] {
        assert!(
            texts.iter().any(|text| text == expected),
            "{expected} in {texts:?}"
        );
    }
    assert!(texts.iter().all(|text| !text.contains('.')), "{texts:?}");
}

fn point(logical: f64, price: f64) -> DrawingPoint {
    DrawingPoint { logical, price }
}

/// Every painted drawing handle as `(center x, center y, square)`: the one shared 12 px
/// pixel-aligned shape with a 2 px primary border (at dpr 1), round or square.
fn painted_handles(frame: &crate::ChartFrame) -> Vec<(f64, f64, bool)> {
    frame.panes[0]
        .main
        .iter()
        .filter_map(|prim| match *prim {
            Prim::RoundRect {
                x,
                y,
                w,
                h,
                radii,
                border_width,
                border_color,
                ..
            } if w == 10.0 && h == 10.0 && border_width == 2.0 && border_color == primary() => {
                assert_eq!(
                    (x.fract(), y.fract()),
                    (0.0, 0.0),
                    "handles are pixel-aligned"
                );
                Some((
                    f64::from(x) + 5.0,
                    f64::from(y) + 5.0,
                    radii.iter().all(|&radius| radius < 5.0),
                ))
            }
            _ => None,
        })
        .collect()
}

/// The painted handles' centers.
fn painted_handle_centers(frame: &crate::ChartFrame) -> Vec<(f64, f64)> {
    painted_handles(frame)
        .into_iter()
        .map(|(x, y, _)| (x, y))
        .collect()
}

/// Distance from `p` to the nearest rendered stroke (polyline segment, horizontal or vertical
/// rule) in the main pane list.
fn distance_to_rendered_stroke(frame: &crate::ChartFrame, p: (f64, f64)) -> f64 {
    let pane = &frame.panes[0];
    let segment = |a: [f32; 2], b: [f32; 2]| {
        distance_to_segment(
            p.0,
            p.1,
            f64::from(a[0]),
            f64::from(a[1]),
            f64::from(b[0]),
            f64::from(b[1]),
        )
    };
    pane.main
        .iter()
        .filter_map(|prim| match *prim {
            Prim::Polyline {
                first_point,
                point_count,
                ..
            } => {
                let start = first_point as usize;
                pane.points[start..start + point_count as usize]
                    .windows(2)
                    .map(|pair| segment(pair[0], pair[1]))
                    .reduce(f64::min)
            }
            Prim::HLine { y, x0, x1, .. } => Some(segment(
                [x0 as f32, y as f32 + 0.5],
                [x1 as f32, y as f32 + 0.5],
            )),
            Prim::VLine { x, y0, y1, .. } => Some(segment(
                [x as f32 + 0.5, y0 as f32],
                [x as f32 + 0.5, y1 as f32],
            )),
            _ => None,
        })
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn projected_anchor_handles_sit_on_their_strokes_and_hit_as_their_anchor() {
    let two = vec![point(2.0, 10.5), point(7.0, 12.5)];
    let three = vec![point(2.0, 10.5), point(5.0, 12.5), point(7.0, 11.0)];
    // A channel width anchor close enough that the opposite boundary stays in the pane.
    let channel = vec![point(2.0, 10.5), point(5.0, 12.5), point(6.0, 12.0)];
    let four = vec![
        point(2.0, 10.5),
        point(4.0, 12.5),
        point(6.0, 10.8),
        point(8.0, 12.0),
    ];
    let cases = [
        (DrawingKind::RegressionTrend, two.clone()),
        (DrawingKind::ParallelChannel, channel.clone()),
        (DrawingKind::FlatTopChannel, channel.clone()),
        (DrawingKind::FlatBottomChannel, channel.clone()),
        (DrawingKind::FibonacciChannel, channel),
        (
            DrawingKind::RotatedRectangle,
            vec![point(2.0, 10.5), point(6.0, 12.0), point(5.0, 11.0)],
        ),
        (DrawingKind::GannSquareFixed, two),
        (DrawingKind::Curve, three.clone()),
        (DrawingKind::DoubleCurve, four),
        (DrawingKind::FibonacciExtension, three.clone()),
        (DrawingKind::FibonacciTrendTime, three.clone()),
        (DrawingKind::AndrewsPitchfork, three.clone()),
        (DrawingKind::SchiffPitchfork, three.clone()),
        (DrawingKind::ModifiedSchiffPitchfork, three.clone()),
        (DrawingKind::InsidePitchfork, three),
    ];
    for (kind, points) in cases {
        let mut chart = settled_chart();
        let id = chart.add_drawing(kind, 0, points.clone(), None).unwrap();
        chart.set_selected_drawing(Some(id));
        let frame = chart.build_frame();
        let handles = painted_handle_centers(&frame);
        assert_eq!(handles.len(), points.len(), "{kind:?}: {handles:?}");
        for (index, &(hx, hy)) in handles.iter().enumerate() {
            assert_eq!(
                chart.hit_test_drawing(hx, hy).map(|hit| (hit.id, hit.part)),
                Some((id, DrawingDragPart::Anchor(index))),
                "{kind:?} handle {index}"
            );
            let distance = distance_to_rendered_stroke(&frame, (hx, hy));
            assert!(
                distance <= 1.5,
                "{kind:?} handle {index} at {:?} is {distance}px off its stroke",
                (hx, hy)
            );
        }
        if kind == DrawingKind::RegressionTrend {
            for (handle, anchor) in handles.iter().zip(&points) {
                let raw = (x_at(&chart, anchor.logical), y_at(&chart, anchor.price));
                assert!(
                    (handle.0 - raw.0).hypot(handle.1 - raw.1) > 1.0,
                    "regression handle {handle:?} follows the fitted line, not the click {raw:?}"
                );
            }
        }
    }
}

#[test]
fn round_tools_render_within_a_tenth_of_a_pixel_of_the_true_curve() {
    let mut chart = settled_chart();
    chart
        .add_drawing(
            DrawingKind::FibonacciCircles,
            0,
            vec![point(3.0, 10.4), point(6.0, 12.8)],
            None,
        )
        .unwrap();
    let frame = chart.build_frame();
    let pane = &frame.panes[0];
    let mut circles = 0;
    for prim in &pane.main {
        let Prim::Polyline {
            first_point,
            point_count,
            ..
        } = *prim
        else {
            continue;
        };
        let first = first_point as usize;
        let ring = &pane.points[first..first + point_count as usize];
        if ring.len() < 9 || ring[0] != ring[ring.len() - 1] {
            continue;
        }
        circles += 1;
        // Uniform samples of a full circle average to its center.
        let samples = &ring[..ring.len() - 1];
        let n = samples.len() as f64;
        let center = samples.iter().fold((0.0, 0.0), |acc, p| {
            (acc.0 + f64::from(p[0]) / n, acc.1 + f64::from(p[1]) / n)
        });
        let distance = |x: f64, y: f64| (x - center.0).hypot(y - center.1);
        let radius = distance(f64::from(ring[0][0]), f64::from(ring[0][1]));
        for pair in ring.windows(2) {
            let mid = (
                (f64::from(pair[0][0]) + f64::from(pair[1][0])) / 2.0,
                (f64::from(pair[0][1]) + f64::from(pair[1][1])) / 2.0,
            );
            let sagitta = radius - distance(mid.0, mid.1);
            assert!(
                sagitta <= 0.11,
                "r={radius}: a chord sits {sagitta}px inside"
            );
        }
    }
    assert!(
        circles >= 3,
        "the fibonacci circle levels render as closed rings"
    );

    // A filled ellipse's fill edge runs exactly under its outline.
    let mut chart = settled_chart();
    chart
        .add_drawing(
            DrawingKind::Ellipse,
            0,
            vec![point(0.5, 13.0), point(9.0, 10.0)],
            Some(r#"{"fill_enabled":true}"#),
        )
        .unwrap();
    let frame = chart.build_frame();
    let pane = &frame.panes[0];
    let outline = pane
        .main
        .iter()
        .find_map(|prim| match *prim {
            Prim::Polyline {
                first_point,
                point_count,
                ..
            } => Some(&pane.points[first_point as usize..(first_point + point_count) as usize]),
            _ => None,
        })
        .unwrap();
    assert!(
        outline.len() > 65,
        "a large ellipse gets more than the old 64 chords"
    );
    // Uniform-angle chords sit cos(step / 2) inside the normalized ellipse; scaled by the larger
    // radius that bounds their pixel deviation.
    let (mut left, mut right, mut top, mut bottom) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for p in outline {
        let (x, y) = (f64::from(p[0]), f64::from(p[1]));
        (left, right, top, bottom) = (left.min(x), right.max(x), top.min(y), bottom.max(y));
    }
    let (cx, cy) = ((left + right) / 2.0, (top + bottom) / 2.0);
    let (rx, ry) = ((right - left) / 2.0, (bottom - top) / 2.0);
    for pair in outline.windows(2) {
        let mid = (
            (f64::from(pair[0][0]) + f64::from(pair[1][0])) / 2.0,
            (f64::from(pair[0][1]) + f64::from(pair[1][1])) / 2.0,
        );
        let norm = ((mid.0 - cx) / rx).hypot((mid.1 - cy) / ry);
        assert!(
            (1.0 - norm) * rx.max(ry) <= 0.12,
            "a chord sits {}px inside",
            (1.0 - norm) * rx.max(ry)
        );
    }
    let Some(&Prim::BandFill {
        upper_first,
        lower_first,
        point_count,
        ..
    }) = pane
        .main
        .iter()
        .find(|prim| matches!(prim, Prim::BandFill { .. }))
    else {
        panic!("filled ellipse");
    };
    let close = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3;
    for first in [upper_first, lower_first] {
        for point in &pane.points[first as usize..(first + point_count) as usize] {
            assert!(
                outline.iter().any(|vertex| close(*vertex, *point)),
                "fill edge {point:?} is off the outline"
            );
        }
    }
}

#[test]
fn ellipse_edge_handles_sit_on_the_outline_and_resize_one_bound() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::Ellipse,
            0,
            vec![point(2.0, 12.5), point(6.0, 10.5)],
            None,
        )
        .unwrap();
    chart.set_selected_drawing(Some(id));
    let frame = chart.build_frame();
    let (l, r) = (x_at(&chart, 2.0), x_at(&chart, 6.0));
    let (t, b) = (y_at(&chart, 12.5), y_at(&chart, 10.5));
    let (cx, cy, rx, ry) = ((l + r) / 2.0, (t + b) / 2.0, (r - l) / 2.0, (b - t) / 2.0);
    let mut handles = frame.panes[0]
        .main
        .iter()
        .filter_map(|prim| match *prim {
            Prim::RoundRect { x, y, w, h, .. } if w == h && w < 20.0 => Some((
                (f64::from(x + w / 2.0) * 10.0).round() / 10.0,
                (f64::from(y + h / 2.0) * 10.0).round() / 10.0,
            )),
            _ => None,
        })
        .collect::<Vec<_>>();
    handles.dedup();
    assert_eq!(handles.len(), 4, "{handles:?}");
    assert!(
        painted_handles(&frame).iter().all(|handle| handle.2),
        "only square edge handles, no round corners"
    );
    for (index, &(hx, hy)) in handles.iter().enumerate() {
        let on = ((hx - cx) / rx).powi(2) + ((hy - cy) / ry).powi(2);
        assert!(
            (on - 1.0).abs() < 0.02,
            "handle {index} {:?}: {on}",
            (hx, hy)
        );
        assert_eq!(
            chart.hit_test_drawing(hx, hy).map(|hit| hit.part),
            Some(DrawingDragPart::Anchor([1, 3, 5, 7][index])),
            "handle {index}"
        );
    }

    // The right-edge handle (slot 3) moves only the right bound, in whole bars.
    assert!(chart.drawing_drag_start_at(r, cy));
    chart.drawing_drag_to(
        r + 2.0 * chart.bar_spacing(),
        cy + 25.0,
        DrawingModifiers::default(),
    );
    chart.drawing_drag_end();
    let mut moved = chart.drawing(id).unwrap().points.clone();
    moved.sort_by(|a, b| a.logical.total_cmp(&b.logical));
    assert_eq!((moved[0].logical, moved[1].logical), (2.0, 8.0));
    let mut prices = moved.iter().map(|p| p.price).collect::<Vec<_>>();
    prices.sort_by(f64::total_cmp);
    assert!((prices[0] - 10.5).abs() < 1e-9 && (prices[1] - 12.5).abs() < 1e-9);
}

#[test]
fn trend_angle_paints_a_dotted_reference_arc_and_signed_angle() {
    let mut chart = settled_chart();
    chart
        .add_drawing(
            DrawingKind::TrendAngle,
            0,
            vec![point(3.0, 10.5), point(6.0, 12.5)],
            None,
        )
        .unwrap();
    let frame = chart.build_frame();
    let pane = &frame.panes[0];
    let start = (x_at(&chart, 3.0), y_at(&chart, 10.5));
    let end = (x_at(&chart, 6.0), y_at(&chart, 12.5));
    let dotted = pane
        .main
        .iter()
        .filter_map(|prim| match *prim {
            Prim::Polyline {
                first_point,
                point_count,
                style: LineStyle::Dotted,
                ..
            } => {
                let first = first_point as usize;
                Some(&pane.points[first..first + point_count as usize])
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(dotted.len(), 2, "a horizontal reference and an arc");
    let near =
        |p: [f32; 2], q: (f64, f64)| (f64::from(p[0]) - q.0).hypot(f64::from(p[1]) - q.1) < 0.5;
    let reference = dotted[0];
    assert_eq!(reference.len(), 2);
    assert!(near(reference[0], start) && near(reference[1], (start.0 + 60.0, start.1)));
    let arc = dotted[1];
    assert!(arc.len() > 2);
    for &p in arc {
        let radius = (f64::from(p[0]) - start.0).hypot(f64::from(p[1]) - start.1);
        assert!(
            (radius - 60.0).abs() < 0.5,
            "the arc is centered on the start"
        );
    }

    let label = pane
        .main
        .iter()
        .find_map(|prim| match prim {
            Prim::Text { text, .. } if text.ends_with('°') => Some(text.clone()),
            _ => None,
        })
        .expect("an angle label");
    let value = label.trim_end_matches('°').parse::<f64>().unwrap();
    let expected = (-(end.1 - start.1)).atan2(end.0 - start.0).to_degrees();
    assert!(expected > 0.0, "a rising line reads a positive angle");
    assert!((value - expected).abs() <= 0.01, "{label} vs {expected}");
}

/// A `RoundRect` edged with a popover token, with its paint index in the pane's main list.
#[derive(Clone, Copy, Debug)]
struct PopoverRoundRect {
    index: usize,
    rect: (f32, f32, f32, f32),
    radii: [f32; 4],
    fill: Color,
    border_width: f32,
    border_color: Color,
}

impl PopoverRoundRect {
    /// Everything but the placement: the chrome two popover boxes must share.
    fn style(&self) -> ([f32; 4], Color, f32, Color) {
        (self.radii, self.fill, self.border_width, self.border_color)
    }
}

/// Every `RoundRect` edged with `popover`'s border, in paint order.
fn popover_round_rects(
    main: &[Prim],
    popover: &crate::frame::PopoverTokens,
) -> Vec<PopoverRoundRect> {
    main.iter()
        .enumerate()
        .filter_map(|(index, prim)| match *prim {
            Prim::RoundRect {
                x,
                y,
                w,
                h,
                radii,
                fill,
                border_width,
                border_color,
            } if border_color == popover.border => Some(PopoverRoundRect {
                index,
                rect: (x, y, w, h),
                radii,
                fill,
                border_width,
                border_color,
            }),
            _ => None,
        })
        .collect()
}

#[test]
fn info_line_paints_one_popover_card_with_three_rows() {
    for theme in [crate::ChartTheme::Dark, crate::ChartTheme::Light] {
        let popover = crate::frame::PopoverTokens::for_theme(theme);
        let mut chart = settled_chart();
        // The delta tooltip is unavailable on candlesticks.
        chart.series[0].kind = crate::SeriesKind::Area;
        // Hosts may restyle the background without `set_theme`; the card follows the surface.
        if theme == crate::ChartTheme::Light {
            chart
                .apply_options(r##"{"layout":{"background":{"color":"#ffffff"}}}"##)
                .unwrap();
        }

        // The brushable-area tooltip's box is the reference chrome.
        let delta = chart
            .add_delta_tooltip(0, crate::DeltaTooltipOptions::default())
            .unwrap();
        assert!(chart.delta_tooltip_mouse_down(chart.time_scale.index_to_coordinate(2)));
        assert!(chart.delta_tooltip_mouse_move(chart.time_scale.index_to_coordinate(7)));
        assert!(chart.delta_tooltip_mouse_up());
        let tooltip = popover_round_rects(&chart.build_frame().panes[0].main, &popover);
        assert_eq!(tooltip.len(), 1, "{theme:?}: {tooltip:?}");
        assert!(chart.clear_delta_tooltip(delta));

        chart
            .add_drawing(
                DrawingKind::InfoLine,
                0,
                vec![point(2.0, 10.5), point(5.0, 12.0)],
                None,
            )
            .unwrap();
        let frame = chart.build_frame();
        let main = &frame.panes[0].main;
        let chrome = popover_round_rects(main, &popover);
        assert_eq!(
            chrome.len(),
            1,
            "{theme:?}: one card, no inner highlight: {chrome:?}"
        );
        let card = chrome[0];
        let secondary_surface = match theme {
            crate::ChartTheme::Light => aeris_charts_core::style::LIGHT_SURFACE_SECONDARY_RGB,
            crate::ChartTheme::Dark => aeris_charts_core::style::DARK_SURFACE_SECONDARY_RGB,
        };
        let surface = popover.surface;
        assert_eq!((surface.r(), surface.g(), surface.b()), secondary_surface);
        assert_eq!(
            card.style(),
            ([6.0; 4], popover.surface, 1.0, popover.border),
            "{theme:?}: the card is the secondary-surface tooltip box"
        );
        let (cx, cy, cw, ch) = card.rect;
        // Same chrome as the brushable-area tooltip; only the placement differs.
        assert_eq!(
            chrome
                .iter()
                .map(PopoverRoundRect::style)
                .collect::<Vec<_>>(),
            tooltip
                .iter()
                .map(PopoverRoundRect::style)
                .collect::<Vec<_>>(),
            "{theme:?}"
        );
        let card_index = card.index;

        let inside = |x: f32, y: f32| x >= cx && x <= cx + cw && y >= cy && y <= cy + ch;
        let mut icon_strokes = 0;
        for (index, prim) in main.iter().enumerate() {
            match prim {
                Prim::Polyline {
                    first_point, color, ..
                } if {
                    let [x, y] = frame.panes[0].points[*first_point as usize];
                    inside(x, y)
                } =>
                {
                    assert_eq!(*color, popover.muted, "{theme:?}: row icons are muted");
                    assert!(card_index < index);
                    icon_strokes += 1;
                }
                Prim::Text { x, y, .. } if inside(*x, *y) => {
                    assert!(
                        card_index < index,
                        "{theme:?}: the rows paint above the card"
                    );
                }
                _ => {}
            }
        }
        assert!(icon_strokes > 0);
        let rows = main
            .iter()
            .filter_map(|prim| match prim {
                Prim::Text {
                    text,
                    x,
                    y,
                    color,
                    size,
                    ..
                } if inside(*x, *y) => {
                    assert_eq!((*color, *size), (popover.foreground, 12.0), "{text}");
                    Some(text.as_str())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert!(
            rows[0].contains('(') && rows[0].contains('%'),
            "{}",
            rows[0]
        );
        assert!(
            rows[1].contains("bars") && rows[1].contains("distance:") && rows[1].contains("px"),
            "{}",
            rows[1]
        );
        assert!(rows[2].ends_with('°'), "{}", rows[2]);
    }
}

#[test]
fn fibonacci_extension_trend_guide_hits_the_drawing() {
    let mut chart = settled_chart();
    let id = chart
        .add_drawing(
            DrawingKind::FibonacciExtension,
            0,
            vec![point(1.0, 10.2), point(4.0, 12.8), point(7.0, 11.0)],
            None,
        )
        .unwrap();
    chart.build_frame();
    let mid = (
        (x_at(&chart, 1.0) + x_at(&chart, 4.0)) / 2.0,
        (y_at(&chart, 10.2) + y_at(&chart, 12.8)) / 2.0,
    );
    assert_eq!(
        chart.hit_test_drawing(mid.0, mid.1).map(|hit| hit.id),
        Some(id)
    );
    assert!(chart.hit_test_drawing(mid.0, mid.1 - 30.0).is_none());
}

/// Geometry strokes and fills in the main pane list (handles and text excluded).
fn geometry_prim_count(frame: &crate::ChartFrame) -> usize {
    frame.panes[0]
        .main
        .iter()
        .filter(|prim| {
            matches!(
                prim,
                Prim::Polyline { .. }
                    | Prim::HLine { .. }
                    | Prim::VLine { .. }
                    | Prim::Triangle { .. }
                    | Prim::AreaFill { .. }
                    | Prim::BandFill { .. }
                    | Prim::RectFrame { .. }
                    | Prim::Rect { .. }
            )
        })
        .count()
}

#[test]
fn every_click_placed_tool_draws_live_after_its_first_anchor() {
    let spots = [
        (2.0, 10.6),
        (4.0, 12.6),
        (5.0, 11.2),
        (6.0, 12.4),
        (7.0, 10.8),
        (8.0, 12.2),
        (9.0, 11.0),
    ];
    let baseline = geometry_prim_count(&settled_chart().build_frame());
    let mut stalled = Vec::new();
    for spec in DRAWING_TOOL_SPECS {
        let DrawingPlacement::ClickAnchors { count } = spec.placement else {
            continue;
        };
        let mut chart = settled_chart();
        assert!(chart.drawing_create_begin(spec.kind, None), "{}", spec.name);
        // After each placed anchor (all but the last), the cursor's next anchor previews live.
        for placed in 1..usize::from(count) {
            let (logical, price) = spots[placed - 1];
            chart.drawing_create_click(
                x_at(&chart, logical),
                y_at(&chart, price),
                DrawingModifiers::default(),
            );
            let (logical, price) = spots[placed];
            chart.drawing_create_move(
                x_at(&chart, logical),
                y_at(&chart, price),
                DrawingModifiers::default(),
            );
            if geometry_prim_count(&chart.build_frame()) <= baseline {
                stalled.push(format!("{} after {placed}/{count}", spec.name));
            }
        }
    }
    assert!(stalled.is_empty(), "no live preview: {stalled:#?}");
}

/// The single image a frame paints, with its destination rect.
fn painted_image(
    frame: &crate::ChartFrame,
) -> Option<([f32; 4], aeris_charts_render::draw_list::RasterImage)> {
    frame.panes[0].main.iter().find_map(|prim| match prim {
        Prim::Image { rect, image, .. } => Some((*rect, image.clone())),
        _ => None,
    })
}

/// Centers of the image's inked pixels (alpha above half), in frame px.
fn inked_pixels(
    rect: [f32; 4],
    image: &aeris_charts_render::draw_list::RasterImage,
) -> Vec<(f64, f64)> {
    image
        .pixels
        .chunks(4)
        .enumerate()
        .filter(|(_, px)| px[3] > 127)
        .map(|(index, _)| {
            let (col, row) = (index as u32 % image.width, index as u32 / image.width);
            (
                f64::from(rect[0]) + f64::from(col) + 0.5,
                f64::from(rect[1]) + f64::from(row) + 0.5,
            )
        })
        .collect()
}

#[test]
fn icon_stamps_paint_solid_builtin_icons_and_registered_images_first() {
    let mut chart = settled_chart();
    let anchor = vec![point(4.0, 11.5)];
    let center = (x_at(&chart, 4.0), y_at(&chart, 11.5));
    let star = chart
        .add_drawing(
            DrawingKind::IconStamp,
            0,
            anchor,
            Some(r##"{"icon_name":"star","icon_size":96,"color":"#ff8000"}"##),
        )
        .unwrap();
    let frame = chart.build_frame();
    let (rect, image) = painted_image(&frame).expect("the star paints as one solid image");
    // A pixel-aligned 96 px square around the anchor, drawn 1:1.
    assert_eq!((image.width, image.height), (96, 96));
    assert_eq!((rect[2], rect[3]), (96.0, 96.0));
    assert_eq!((rect[0].fract(), rect[1].fract()), (0.0, 0.0));
    assert!((f64::from(rect[0]) + 48.0 - center.0).abs() <= 0.5);
    assert!((f64::from(rect[1]) + 48.0 - center.1).abs() <= 0.5);
    // Solid: the center is fully inked in the drawing color, the corners are clear.
    let at = |col: usize, row: usize| &image.pixels[(row * 96 + col) * 4..][..4];
    assert_eq!(at(48, 50), &[255, 128, 0, 255]);
    assert_eq!(at(1, 1)[3], 0);
    assert!(inked_pixels(rect, &image).len() > 96 * 96 / 4);
    // Rebuilding reuses the cached raster.
    let again = painted_image(&chart.build_frame()).unwrap().1;
    assert_eq!(again.key, image.key);
    // A recolor rasterizes a new image under a new key.
    assert!(chart.drawing_apply_options(star, r##"{"color":"#00a0ff"}"##));
    let recolored = painted_image(&chart.build_frame()).unwrap().1;
    assert_ne!(recolored.key, image.key);
    assert_eq!(
        &recolored.pixels[(50 * 96 + 48) * 4..][..4],
        &[0, 160, 255, 255]
    );

    // A host-registered image under the same name wins over the built-in icon.
    assert!(chart.set_drawing_icon("star", 2, 2, vec![255; 16].into()));
    let (_, registered) = painted_image(&chart.build_frame()).unwrap();
    assert_eq!((registered.width, registered.height), (2, 2));
    assert!(chart.remove_drawing(star));

    let catalog = ChartEngine::builtin_drawing_icons();
    assert_eq!(catalog.len(), 59);
    assert!(catalog.iter().any(|icon| icon.name == "currency-btc"));
    for icon in &catalog {
        assert!(
            icon.svg.starts_with("<svg ")
                && icon.svg.contains("fill=\"currentColor\"")
                && icon.svg.ends_with("</svg>"),
            "{}",
            icon.name
        );
    }
}

#[test]
fn selected_icons_frame_their_box_and_resize_from_any_corner() {
    for kind in [DrawingKind::IconStamp, DrawingKind::ArrowMarkerUp] {
        let mut chart = settled_chart();
        let options = if kind == DrawingKind::IconStamp {
            r#"{"icon_name":"star","icon_size":40}"#
        } else {
            r#"{"icon_size":40}"#
        };
        let id = chart
            .add_drawing(kind, 0, vec![point(4.0, 11.5)], Some(options))
            .unwrap();
        chart.set_selected_drawing(Some(id));
        let frame = chart.build_frame();
        // A 1 px frame on the icon's square and a round handle on each corner.
        let (rect, _) = painted_image(&frame).expect("the icon image");
        let edge = f64::from(rect[2]);
        assert!(frame.panes[0].main.iter().any(|prim| matches!(
            prim,
            Prim::RectFrame { rect: frame_rect, border: 1, color }
                if *color == primary()
                    && f64::from(frame_rect.x) == f64::from(rect[0])
                    && f64::from(frame_rect.w) == edge
        )));
        let handles = painted_handles(&frame);
        assert_eq!(handles.len(), 4, "{kind:?}: {handles:?}");
        assert!(
            handles.iter().all(|handle| !handle.2),
            "round corner handles"
        );
        let (left, top) = (f64::from(rect[0]), f64::from(rect[1]));
        let corners = [
            (left, top),
            (left + edge, top),
            (left + edge, top + edge),
            (left, top + edge),
        ];
        for (corner, &(cx, cy)) in corners.iter().enumerate() {
            let hit = chart.hit_test_drawing(cx, cy).unwrap();
            assert_eq!(hit.part, DrawingDragPart::Anchor(corner), "{kind:?}");
            assert!(hit.cursor.ends_with("-resize"));
        }

        // Dragging the bottom-right corner outward grows the icon uniformly and keeps its anchor.
        let before = chart.drawing(id).unwrap().points.clone();
        let (cx, cy) = corners[2];
        assert!(chart.drawing_drag_start_at(cx, cy));
        chart.drawing_drag_to(cx + 30.0, cy + 10.0, DrawingModifiers::default());
        chart.drawing_drag_end();
        let grown = chart.drawing(id).unwrap();
        assert!(grown.icon_size > 50.0, "{kind:?}: {}", grown.icon_size);
        assert_eq!(grown.points, before, "resizing never moves the anchor");
        // Undo restores the size; a cancelled resize leaves it untouched.
        assert!(chart.undo());
        assert_eq!(chart.drawing(id).unwrap().icon_size, 40.0);
        chart.build_frame();
        assert!(chart.drawing_drag_start_at(cx, cy));
        chart.drawing_drag_to(cx + 300.0, cy + 300.0, DrawingModifiers::default());
        assert_eq!(chart.drawing(id).unwrap().icon_size, 256.0, "bounded");
        chart.drawing_drag_cancel();
        assert_eq!(chart.drawing(id).unwrap().icon_size, 40.0);
    }
}

#[test]
fn arrow_markers_paint_a_solid_arrow_with_its_tip_on_the_anchor() {
    for (kind, tip_side) in [
        (DrawingKind::ArrowMarkerUp, (0.0, -1.0)),
        (DrawingKind::ArrowMarkerDown, (0.0, 1.0)),
        (DrawingKind::ArrowMarkerLeft, (-1.0, 0.0)),
        (DrawingKind::ArrowMarkerRight, (1.0, 0.0)),
    ] {
        let mut chart = settled_chart();
        let id = chart
            .add_drawing(
                kind,
                0,
                vec![point(4.0, 11.5)],
                Some(r#"{"icon_size":120}"#),
            )
            .unwrap();
        let anchor = (x_at(&chart, 4.0), y_at(&chart, 11.5));
        let (rect, image) = painted_image(&chart.build_frame()).expect("a solid arrow image");
        // The inked pixel furthest in the arrow's direction is its tip, on the anchor (within
        // the half-pixel square snap plus the tip's anti-aliased rounding).
        let inked = inked_pixels(rect, &image);
        let reach = |p: &(f64, f64)| p.0 * tip_side.0 + p.1 * tip_side.1;
        let furthest = inked.iter().map(reach).fold(f64::MIN, f64::max);
        let tip_row = inked
            .iter()
            .filter(|p| reach(p) > furthest - 0.5)
            .collect::<Vec<_>>();
        let n = tip_row.len() as f64;
        let tip = tip_row
            .iter()
            .fold((0.0, 0.0), |acc, p| (acc.0 + p.0 / n, acc.1 + p.1 / n));
        let along = (tip.0 - anchor.0) * tip_side.0 + (tip.1 - anchor.1) * tip_side.1;
        let across = (tip.0 - anchor.0) * tip_side.1 - (tip.1 - anchor.1) * tip_side.0;
        assert!(
            along.abs() <= 2.0 && across.abs() <= 2.0,
            "{kind:?}: tip {tip:?} vs anchor {anchor:?}"
        );
        // The body extends away from the tip and is grabbable there.
        let body = (anchor.0 - tip_side.0 * 50.0, anchor.1 - tip_side.1 * 50.0);
        assert_eq!(
            chart.hit_test_drawing(body.0, body.1).map(|hit| hit.id),
            Some(id),
            "{kind:?}"
        );
        // Size is editable up to 256 px and bounded.
        assert!(chart.drawing_apply_options(id, r#"{"icon_size":256}"#));
        assert!(!chart.drawing_apply_options(id, r#"{"icon_size":300}"#));
        assert!(!chart.drawing_apply_options(id, r#"{"icon_name":"star"}"#));
        let saved = chart.export_state_json().unwrap();
        let mut restored = settled_chart();
        restored.import_state_json(&saved).unwrap();
        assert_eq!(restored.drawing(id).unwrap().icon_size, 256.0);
    }
}

/// Whether segment `a`-`b` crosses the axis-aligned box `[left, top, right, bottom]`.
fn segment_hits_box(a: (f64, f64), b: (f64, f64), [left, top, right, bottom]: [f64; 4]) -> bool {
    let inside = |p: (f64, f64)| p.0 > left && p.0 < right && p.1 > top && p.1 < bottom;
    if inside(a) || inside(b) {
        return true;
    }
    let crosses = |p: (f64, f64), q: (f64, f64), r: (f64, f64), s: (f64, f64)| {
        let cross = |o: (f64, f64), u: (f64, f64), v: (f64, f64)| {
            (u.0 - o.0) * (v.1 - o.1) - (u.1 - o.1) * (v.0 - o.0)
        };
        let (d1, d2) = (cross(r, s, p), cross(r, s, q));
        let (d3, d4) = (cross(p, q, r), cross(p, q, s));
        d1 * d2 < 0.0 && d3 * d4 < 0.0
    };
    let corners = [(left, top), (right, top), (right, bottom), (left, bottom)];
    (0..4).any(|i| crosses(a, b, corners[i], corners[(i + 1) % 4]))
}

#[test]
fn drawing_labels_never_sit_on_their_own_strokes() {
    let cases = [
        (
            DrawingKind::PatternXabcd,
            vec![
                point(1.0, 11.0),
                point(2.5, 12.6),
                point(4.0, 10.6),
                point(6.0, 12.2),
                point(8.0, 10.4),
            ],
        ),
        (
            DrawingKind::ElliottImpulse,
            vec![
                point(1.0, 10.4),
                point(2.0, 11.6),
                point(3.0, 10.9),
                point(5.0, 12.7),
                point(6.0, 11.8),
                point(8.0, 12.9),
            ],
        ),
        (
            DrawingKind::FibonacciSpeedArcs,
            vec![point(2.0, 11.0), point(6.0, 11.0)],
        ),
        (
            DrawingKind::AndrewsPitchfork,
            vec![point(2.0, 10.5), point(5.0, 12.5), point(6.0, 11.0)],
        ),
        (
            DrawingKind::GannBox,
            vec![point(2.0, 10.5), point(7.0, 12.5)],
        ),
        (
            DrawingKind::FibonacciChannel,
            vec![point(2.0, 10.5), point(5.0, 12.5), point(6.0, 10.6)],
        ),
        (
            DrawingKind::FibonacciRetracement,
            vec![point(2.0, 10.5), point(7.0, 12.5)],
        ),
        (
            DrawingKind::FibonacciExtension,
            vec![point(1.0, 10.5), point(4.0, 12.8), point(6.0, 11.0)],
        ),
        (
            DrawingKind::FibonacciSpeedFan,
            vec![point(2.0, 10.4), point(7.0, 12.6)],
        ),
        (
            DrawingKind::FibonacciCircles,
            vec![point(3.0, 11.0), point(5.0, 11.8)],
        ),
        (
            DrawingKind::FibonacciWedge,
            vec![point(2.0, 11.0), point(7.0, 12.6), point(7.0, 10.4)],
        ),
        (
            DrawingKind::SchiffPitchfork,
            vec![point(2.0, 10.5), point(5.0, 12.5), point(6.0, 11.0)],
        ),
        (
            DrawingKind::GannSquare,
            vec![point(2.0, 10.5), point(7.0, 12.5)],
        ),
        (
            DrawingKind::PatternAbcd,
            vec![
                point(1.0, 10.5),
                point(3.0, 12.5),
                point(5.0, 11.0),
                point(7.0, 12.8),
            ],
        ),
        (
            DrawingKind::ElliottCorrection,
            vec![
                point(1.0, 12.5),
                point(3.0, 10.6),
                point(5.0, 11.8),
                point(7.0, 10.3),
            ],
        ),
        (
            DrawingKind::Forecast,
            vec![point(3.0, 10.8), point(7.0, 12.4)],
        ),
    ];
    for (kind, points) in cases {
        let mut chart = settled_chart();
        chart.add_drawing(kind, 0, points, None).unwrap();
        let frame = chart.build_frame();
        let pane = &frame.panes[0];
        let mut strokes = Vec::new();
        for prim in &pane.main {
            match *prim {
                Prim::Polyline {
                    first_point,
                    point_count,
                    ..
                } => {
                    let run =
                        &pane.points[first_point as usize..(first_point + point_count) as usize];
                    for pair in run.windows(2) {
                        strokes.push((
                            (f64::from(pair[0][0]), f64::from(pair[0][1])),
                            (f64::from(pair[1][0]), f64::from(pair[1][1])),
                        ));
                    }
                }
                Prim::HLine { y, x0, x1, .. } => strokes.push((
                    (f64::from(x0), f64::from(y) + 0.5),
                    (f64::from(x1), f64::from(y) + 0.5),
                )),
                Prim::VLine { x, y0, y1, .. } => strokes.push((
                    (f64::from(x) + 0.5, f64::from(y0)),
                    (f64::from(x) + 0.5, f64::from(y1)),
                )),
                _ => {}
            }
        }
        let mut labels: Vec<[f64; 4]> = Vec::new();
        for prim in &pane.main {
            let Prim::Text {
                text,
                x,
                y,
                size,
                align,
                ..
            } = prim
            else {
                continue;
            };
            // The headless fixture measures 0.6 em per character.
            let (x, y, size) = (f64::from(*x), f64::from(*y), f64::from(*size));
            let width = text.chars().count() as f64 * size * 0.6;
            let left = match align {
                aeris_charts_render::draw_list::TextAlign::Left => x,
                aeris_charts_render::draw_list::TextAlign::Center => x - width / 2.0,
                aeris_charts_render::draw_list::TextAlign::Right => x - width,
            };
            // The glyph run itself, shrunk by a pixel so touching edges do not count.
            let run = [
                left + 1.0,
                y - size * 0.5 + 1.0,
                left + width - 1.0,
                y + size * 0.5 - 1.0,
            ];
            for &(a, b) in &strokes {
                assert!(
                    !segment_hits_box(a, b, run),
                    "{kind:?}: label {text:?} at {run:?} sits on stroke {a:?}-{b:?}"
                );
            }
            // Nor on another of the drawing's labels.
            for other in &labels {
                let overlap = run[0] < other[2]
                    && other[0] < run[2]
                    && run[1] < other[3]
                    && other[1] < run[3];
                assert!(
                    !overlap,
                    "{kind:?}: label {text:?} at {run:?} overlaps {other:?}"
                );
            }
            labels.push(run);
        }
        assert!(!labels.is_empty(), "{kind:?} paints labels");
    }
}

#[test]
fn idle_position_progress_keeps_its_drawing_z_order() {
    use aeris_charts_render::color::Color;

    let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
    let times = [0.0, 60.0, 120.0, 180.0, 240.0];
    let values = [10.0, 11.0, 12.0, 11.5, 12.5];
    chart
        .set_series_data(0, &times, &values, &values, &values, &values)
        .unwrap();
    chart.time_scale.set_width(800.0);
    chart.fit_content();
    let position = chart
        .add_drawing(
            DrawingKind::LongPosition,
            0,
            vec![
                DrawingPoint {
                    logical: 1.0,
                    price: 12.0,
                },
                DrawingPoint {
                    logical: 4.0,
                    price: 14.0,
                },
                DrawingPoint {
                    logical: 1.0,
                    price: 9.0,
                },
            ],
            None,
        )
        .unwrap();
    let rectangle = chart
        .add_drawing(
            DrawingKind::Rectangle,
            0,
            vec![
                DrawingPoint {
                    logical: 0.5,
                    price: 13.5,
                },
                DrawingPoint {
                    logical: 4.0,
                    price: 10.0,
                },
            ],
            None,
        )
        .unwrap();
    chart.set_selected_drawing(None);

    let frame = chart.build_frame();
    let (pr, pg, pb) = aeris_charts_core::style::DEFAULT_POSITIVE_RGB;
    let reward = Color::rgb(pr, pg, pb);
    let progress_fill = Color::rgba(
        reward.r(),
        reward.g(),
        reward.b(),
        crate::frame::POSITION_PROGRESS_ALPHA,
    );
    let progress_index = frame.panes[0]
        .main
        .iter()
        .position(|prim| matches!(prim, Prim::Rect { color, .. } if *color == progress_fill))
        .expect("reward travel overlay");
    let segment = |chart: &ChartEngine, id| {
        *chart
            .frame_drawing_segments(0)
            .iter()
            .find(|segment| segment.drawing_id == Some(id))
            .expect("drawing segment")
    };
    let (position_segment, rectangle_segment) =
        (segment(&chart, position), segment(&chart, rectangle));
    assert!(
        (position_segment.start..position_segment.end).contains(&progress_index),
        "progress belongs to its position's segment, not to pane chrome"
    );
    assert!(
        progress_index < rectangle_segment.start,
        "an idle position's progress must stay below drawings stacked above it"
    );

    // A data tick moves progress; the retained segment revision changes so WebGPU re-uploads it.
    let series = chart.series[0].id;
    assert!(chart.update_series_bar(series, 240.0, [13.0; 4]));
    chart.build_frame();
    assert_ne!(
        segment(&chart, position).revision,
        position_segment.revision
    );
}

fn all_kinds() -> impl Iterator<Item = DrawingKind> {
    (0..=u8::MAX).filter_map(DrawingKind::from_u8)
}

#[test]
fn every_schema_property_is_a_live_option_that_accepts_its_default() {
    use crate::DrawingPropertyGroup as Group;
    for kind in all_kinds() {
        let schema = crate::drawing_property_schema(kind, crate::ChartLanguage::English);
        assert_eq!(schema.revision, crate::DRAWING_CONTRACT_REVISION);
        let mut drawing = Drawing::new(0, kind, 0, Vec::new());
        let options = drawing.options_json();
        let mut names = std::collections::HashSet::new();
        for property in &schema.properties {
            let name = property.name.as_str();
            assert!(names.insert(name), "{kind:?} lists {name} twice");
            assert_eq!(
                options.get(name),
                Some(&property.default),
                "{kind:?} schema property {name} must be a stored option"
            );
            let patch: DrawingPatch =
                serde_json::from_value(serde_json::json!({ name: property.default.clone() }))
                    .unwrap_or_else(|error| panic!("{kind:?} {name}: {error}"));
            assert!(
                drawing.apply_patch(patch),
                "{kind:?} rejects its own {name} default"
            );
            if let (Some(value), Some(min), Some(max)) =
                (property.default.as_f64(), property.min, property.max)
            {
                assert!(
                    (min..=max).contains(&value),
                    "{kind:?} {name} default {value} is outside [{min}, {max}]"
                );
            }
            if property.toolbar {
                assert!(
                    matches!(property.group, Group::Style | Group::Text),
                    "{kind:?} toolbar property {name} must be a style or text property"
                );
            }
        }
        assert_eq!(drawing.options_json(), options, "{kind:?}");
        match kind.anchor_axes() {
            Some(axes) => {
                assert_eq!(schema.anchors.len(), kind.anchor_count(), "{kind:?}");
                assert_eq!(axes.len(), schema.anchors.len(), "{kind:?}");
            }
            None => assert!(schema.anchors.is_empty(), "{kind:?}"),
        }
    }
}

#[test]
fn schema_lists_only_what_each_kind_paints() {
    let names = |kind| {
        crate::drawing_property_schema(kind, crate::ChartLanguage::English)
            .properties
            .into_iter()
            .map(|property| property.name)
            .collect::<Vec<_>>()
    };
    let trend = names(DrawingKind::TrendLine);
    for name in [
        "color",
        "width",
        "style",
        "stroke_end",
        "extend_right",
        "middle_point_visible",
        "price_labels_visible",
        "labels",
        "stats_position",
        "text",
    ] {
        assert!(trend.iter().any(|property| property == name), "{name}");
    }
    assert!(!trend.iter().any(|property| property == "fill_enabled"));

    let long =
        crate::drawing_property_schema(DrawingKind::LongPosition, crate::ChartLanguage::English);
    let toolbar = long
        .properties
        .iter()
        .filter(|property| property.toolbar)
        .map(|property| property.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        toolbar,
        ["position_profit_color", "position_loss_color", "text_color"]
    );
    let anchors = long
        .anchors
        .iter()
        .map(|anchor| (anchor.label.as_str(), anchor.price, anchor.time))
        .collect::<Vec<_>>();
    assert_eq!(
        anchors,
        [
            ("Entry", true, true),
            ("Target", true, true),
            ("Stop", true, false)
        ]
    );

    let fib = names(DrawingKind::FibonacciRetracement);
    for name in [
        "level_trend_line",
        "level_label_v_align",
        "levels",
        "text_size",
    ] {
        assert!(fib.iter().any(|property| property == name), "{name}");
    }
    assert!(!fib.iter().any(|property| property == "text_color"));
    assert!(
        crate::drawing_property_schema(DrawingKind::Brush, crate::ChartLanguage::English)
            .anchors
            .is_empty()
    );
}

#[test]
fn settings_session_commits_one_undo_step_and_cancel_restores_the_drawing() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    let original = chart.drawing(id).unwrap().clone();

    assert!(chart.begin_drawing_options_edit(id));
    assert_eq!(chart.drawing_options_edit(), Some(id));
    assert!(chart.drawing_apply_options(id, r##"{"color":"#ff0000"}"##));
    assert!(chart.drawing_apply_options(id, r#"{"width":4}"#));
    assert!(chart.set_drawing_anchor(id, 1, 13.0, None));
    assert!(chart.commit_drawing_options_edit());
    assert_eq!(chart.drawing_options_edit(), None);
    let edited = chart.drawing(id).unwrap().clone();
    assert_ne!(edited, original);
    assert_eq!(edited.points[1].price, 13.0);
    assert!(chart.undo());
    assert_eq!(
        chart.drawing(id),
        Some(&original),
        "one undo reverts the whole session"
    );
    assert!(chart.redo());
    assert_eq!(chart.drawing(id), Some(&edited));

    assert!(chart.begin_drawing_options_edit(id));
    assert!(chart.drawing_apply_options(id, r#"{"width":9}"#));
    assert_eq!(chart.drawing(id).unwrap().width, 9.0, "edits preview live");
    assert!(chart.cancel_drawing_options_edit());
    assert_eq!(chart.drawing(id), Some(&edited));
    assert!(chart.undo(), "cancel adds no history entry");
    assert_eq!(chart.drawing(id), Some(&original));

    // Undo during an open session commits it first, then reverts it.
    assert!(chart.begin_drawing_options_edit(id));
    assert!(chart.drawing_apply_options(id, r#"{"width":3}"#));
    assert!(chart.undo());
    assert_eq!(chart.drawing_options_edit(), None);
    assert_eq!(chart.drawing(id), Some(&original));

    // Removing the edited drawing commits the session, so both steps stay undoable.
    assert!(chart.begin_drawing_options_edit(id));
    assert!(chart.drawing_apply_options(id, r#"{"width":6}"#));
    assert!(chart.remove_drawing(id));
    assert_eq!(chart.drawing_options_edit(), None);
    assert!(chart.undo());
    assert_eq!(chart.drawing(id).unwrap().width, 6.0);
    assert!(chart.undo());
    assert_eq!(chart.drawing(id), Some(&original));
}

#[test]
fn templates_carry_style_but_never_identity_content_or_state() {
    let mut chart = settled_chart();
    let source = add_trend(&mut chart);
    assert!(chart.drawing_apply_options(
        source,
        r##"{"color":"#00ff00","width":3,"text":"source text","locked":true,"name":"Source"}"##
    ));
    let template: serde_json::Value =
        serde_json::from_str(&chart.drawing_template_json(source, "Green").unwrap()).unwrap();
    for key in [
        "name", "text", "locked", "visible", "revision", "z_order", "group_id",
    ] {
        assert!(template["options"].get(key).is_none(), "{key}");
    }
    assert_eq!(template["options"]["width"], 3.0);

    let target = add_trend(&mut chart);
    let mut foreign = template.clone();
    foreign["options"]["text"] = serde_json::json!("injected");
    foreign["options"]["visible"] = serde_json::json!(false);
    assert!(chart.apply_drawing_template_json(target, &foreign.to_string()));
    let target = chart.drawing(target).unwrap();
    assert_eq!(target.width, 3.0);
    assert_eq!(target.color, chart.drawing(source).unwrap().color);
    assert!(target.text.is_empty());
    assert!(target.visible);
    assert!(!target.locked);
}

#[test]
fn line_position_and_fibonacci_style_fields_round_trip_through_persistence() {
    let mut chart = settled_chart();
    let trend = add_trend(&mut chart);
    assert!(chart.drawing_apply_options(
        trend,
        r#"{"middle_point_visible":true,"price_labels_visible":true,"stats_position":"left","stats_always_visible":true,"text_size":null}"#
    ));
    let fib = chart
        .add_drawing(
            DrawingKind::FibonacciRetracement,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.5,
                },
                DrawingPoint {
                    logical: 7.0,
                    price: 12.5,
                },
            ],
            None,
        )
        .unwrap();
    assert!(chart.drawing_apply_options(
        fib,
        r#"{"level_label_v_align":"bottom","level_trend_line":true}"#
    ));
    assert!(!chart.drawing_apply_options(fib, r#"{"level_label_v_align":"sideways"}"#));
    assert!(!chart.drawing_apply_options(trend, r#"{"level_trend_line":true}"#));
    let long = chart
        .add_drawing(
            DrawingKind::LongPosition,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 11.5,
                },
                DrawingPoint {
                    logical: 7.0,
                    price: 12.5,
                },
                DrawingPoint {
                    logical: 2.0,
                    price: 10.5,
                },
            ],
            None,
        )
        .unwrap();
    assert!(chart.drawing_apply_options(
        long,
        r##"{"position_profit_color":"#112233","position_loss_color":"#445566","text_color":"#ffffff"}"##
    ));

    let saved = chart.export_state_json().unwrap();
    let mut restored = settled_chart();
    restored.import_state_json(&saved).unwrap();
    for id in [trend, fib, long] {
        let (before, after) = (chart.drawing(id).unwrap(), restored.drawing(id).unwrap());
        assert_eq!(
            after.options_json(),
            before.options_json(),
            "{:?}",
            before.kind
        );
    }
    let restored_fib = restored.drawing(fib).unwrap();
    assert_eq!(restored_fib.level_label_v_align, DrawingTextVAlign::Bottom);
    assert!(restored_fib.level_trend_line);
    assert_eq!(
        restored.drawing(trend).unwrap().stats_position,
        DrawingTextHAlign::Left
    );
}

#[test]
fn widths_are_bounded_and_null_text_size_resets_to_the_follow_default() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    assert!(chart.drawing_apply_options(id, r#"{"width":500,"text_size":20}"#));
    let drawing = chart.drawing(id).unwrap();
    assert_eq!(drawing.width, MAX_DRAWING_WIDTH);
    assert_eq!(drawing.text_size, Some(20.0));
    assert!(chart.drawing_apply_options(id, r#"{"text_size":null}"#));
    assert_eq!(chart.drawing(id).unwrap().text_size, None);
}

#[test]
fn interval_ranges_show_a_drawing_only_inside_the_listed_span() {
    use crate::{DrawingInterval, DrawingIntervalRange, DrawingIntervalUnit as Unit};
    let visibility = crate::DrawingIntervalVisibility {
        enabled: true,
        intervals: vec![DrawingInterval {
            unit: Unit::Days,
            value: 1.0,
        }],
        ranges: vec![DrawingIntervalRange {
            unit: Unit::Minutes,
            min: 1.0,
            max: 15.0,
        }],
    };
    assert!(visibility.validate());
    let at = |unit, value| visibility.allows(Some(DrawingInterval { unit, value }));
    assert!(at(Unit::Minutes, 1.0));
    assert!(at(Unit::Minutes, 15.0));
    assert!(!at(Unit::Minutes, 30.0));
    assert!(!at(Unit::Hours, 5.0));
    assert!(at(Unit::Days, 1.0));
    assert!(
        !crate::DrawingIntervalVisibility {
            ranges: vec![DrawingIntervalRange {
                unit: Unit::Hours,
                min: 4.0,
                max: 1.0,
            }],
            ..visibility.clone()
        }
        .validate()
    );
}

#[test]
fn anchor_coordinates_read_and_write_utc_time() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    let (price, time) = chart.drawing_anchor(id, 0).unwrap();
    assert_eq!(price, 10.5);
    assert_eq!(time, Some(2.0 * 3600.0));
    assert!(chart.set_drawing_anchor(id, 0, 11.25, Some(4.5 * 3600.0)));
    let point = chart.drawing(id).unwrap().points[0];
    assert_eq!(point.price, 11.25);
    assert!((point.logical - 4.5).abs() < 1e-9);
    assert!(!chart.set_drawing_anchor(id, 5, 11.0, None));
    assert!(!chart.set_drawing_anchor(id, 0, f64::NAN, None));
}

#[test]
fn custom_position_colors_and_fibonacci_trend_line_reach_the_frame() {
    use aeris_charts_render::draw_list::LineStyle;
    let mut chart = settled_chart();
    let long = chart
        .add_drawing(
            DrawingKind::LongPosition,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 11.5,
                },
                DrawingPoint {
                    logical: 7.0,
                    price: 12.5,
                },
                DrawingPoint {
                    logical: 2.0,
                    price: 10.5,
                },
            ],
            None,
        )
        .unwrap();
    assert!(chart.drawing_apply_options(long, r##"{"position_profit_color":"#112233"}"##));
    let frame = chart.build_frame();
    assert!(frame.panes[0].main.iter().any(|prim| matches!(
        prim,
        Prim::Rect { color, .. } if (color.r(), color.g(), color.b()) == (0x11, 0x22, 0x33)
    )));
    assert!(chart.remove_drawing(long));

    let fib = chart
        .add_drawing(
            DrawingKind::FibonacciRetracement,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.5,
                },
                DrawingPoint {
                    logical: 7.0,
                    price: 12.5,
                },
            ],
            None,
        )
        .unwrap();
    let dashed = |chart: &mut ChartEngine| {
        chart.build_frame().panes[0]
            .main
            .iter()
            .filter(|prim| {
                matches!(
                    prim,
                    Prim::Polyline {
                        style: LineStyle::Dashed,
                        ..
                    }
                )
            })
            .count()
    };
    let before = dashed(&mut chart);
    assert!(chart.drawing_apply_options(fib, r#"{"level_trend_line":true}"#));
    assert_eq!(dashed(&mut chart), before + 1);
}

#[test]
fn painted_colors_report_what_the_frame_paints_for_unset_options() {
    use aeris_charts_render::color::Color;

    let mut chart = settled_chart();
    let painted = |chart: &ChartEngine, id: DrawingId| {
        let json: serde_json::Value =
            serde_json::from_str(&chart.drawing_painted_colors_json(id).unwrap()).unwrap();
        move |name: &str| {
            json.get(name)
                .and_then(|css| Color::parse_css(css.as_str()?))
        }
    };
    let rgb = |color: Color| (color.r(), color.g(), color.b());
    let rect_rgbs = |chart: &mut ChartEngine| {
        chart.build_frame().panes[0]
            .main
            .iter()
            .filter_map(|prim| match prim {
                Prim::Rect { color, .. } => Some(*color),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    let long = chart
        .add_drawing(
            DrawingKind::LongPosition,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 11.5,
                },
                DrawingPoint {
                    logical: 7.0,
                    price: 12.5,
                },
                DrawingPoint {
                    logical: 2.0,
                    price: 10.5,
                },
            ],
            None,
        )
        .unwrap();
    let options: serde_json::Value =
        serde_json::from_str(&chart.drawing_options_json(long).unwrap()).unwrap();
    assert_eq!(
        (
            &options["position_profit_color"],
            &options["position_loss_color"]
        ),
        (&serde_json::json!(""), &serde_json::json!("")),
        "a new position follows the theme"
    );
    let colors = painted(&chart, long);
    let (profit, loss) = (
        colors("position_profit_color").expect("painted profit"),
        colors("position_loss_color").expect("painted stop"),
    );
    let zones = rect_rgbs(&mut chart);
    assert!(zones.iter().any(|zone| rgb(*zone) == rgb(profit)));
    assert!(zones.iter().any(|zone| rgb(*zone) == rgb(loss)));
    assert_eq!(
        colors("text_color"),
        None,
        "position labels contrast per zone"
    );
    assert!(chart.drawing_apply_options(long, r##"{"position_profit_color":"#112233"}"##));
    assert_eq!(
        painted(&chart, long)("position_profit_color"),
        Some(Color::rgb(0x11, 0x22, 0x33))
    );
    assert!(chart.remove_drawing(long));

    let rectangle = chart
        .add_drawing(
            DrawingKind::Rectangle,
            0,
            vec![
                DrawingPoint {
                    logical: 2.0,
                    price: 10.5,
                },
                DrawingPoint {
                    logical: 7.0,
                    price: 12.5,
                },
            ],
            None,
        )
        .unwrap();
    assert!(chart.drawing_apply_options(rectangle, r##"{"color":"#ff9900","fill_enabled":true}"##));
    let colors = painted(&chart, rectangle);
    let fill = colors("fill_color").expect("painted fill");
    assert_eq!(colors("color"), Some(Color::rgb(0xff, 0x99, 0x00)));
    assert_eq!((rgb(fill), fill.a()), ((0xff, 0x99, 0x00), 51));
    assert_eq!(colors("text_color"), Some(Color::rgb(0xff, 0x99, 0x00)));
    assert!(
        rect_rgbs(&mut chart).contains(&fill),
        "the frame paints that fill"
    );
    assert!(
        chart.drawing_apply_options(rectangle, r##"{"fill_color":"#12345633","text":"Zone"}"##)
    );
    let ink = Color::rgb(0x12, 0x34, 0x56);
    assert_eq!(painted(&chart, rectangle)("text_color"), Some(ink));
    assert!(
        chart.build_frame().panes[0]
            .main
            .iter()
            .any(|prim| matches!(
                prim, Prim::Text { text, color, .. } if text == "Zone" && *color == ink
            ))
    );
    assert!(chart.drawing_apply_options(rectangle, r##"{"text_color":"#abcdfe"}"##));
    assert!(chart.drawing_apply_options(rectangle, r##"{"fill_color":"#99003322"}"##));
    assert_eq!(
        painted(&chart, rectangle)("text_color"),
        Some(Color::rgb(0xab, 0xcd, 0xfe))
    );
}

#[test]
fn trend_line_stats_card_follows_its_visibility_setting() {
    let mut chart = settled_chart();
    let id = add_trend(&mut chart);
    let cards = |chart: &mut ChartEngine| {
        let popover = chart.popover_tokens();
        chart.build_frame().panes[0]
            .main
            .iter()
            .filter(|prim| {
                matches!(prim, Prim::RoundRect { fill, border_color, .. }
                    if *fill == popover.surface && *border_color == popover.border)
            })
            .count()
    };
    let baseline = cards(&mut chart);
    chart.set_selected_drawing(Some(id));
    let selected_baseline = cards(&mut chart);
    chart.set_selected_drawing(None);
    assert!(chart.drawing_apply_options(
        id,
        r#"{"labels":[{"metric":"price_change","visible":true,"position":"on"}],"stats_always_visible":false}"#
    ));
    assert_eq!(
        cards(&mut chart),
        baseline,
        "a selection-only card hides while unselected"
    );
    chart.set_selected_drawing(Some(id));
    assert_eq!(cards(&mut chart), selected_baseline + 1);
    chart.set_selected_drawing(None);
    assert!(chart.drawing_apply_options(id, r#"{"stats_always_visible":true}"#));
    assert_eq!(cards(&mut chart), baseline + 1);
}

fn add_rectangle(chart: &mut ChartEngine, logical: f64, price: f64) -> DrawingId {
    chart
        .add_drawing(
            DrawingKind::Rectangle,
            0,
            vec![
                DrawingPoint { logical, price },
                DrawingPoint {
                    logical: logical + 2.0,
                    price: price + 1.0,
                },
            ],
            None,
        )
        .unwrap()
}

fn add_text(chart: &mut ChartEngine) -> DrawingId {
    chart
        .add_drawing(
            DrawingKind::Text,
            0,
            vec![DrawingPoint {
                logical: 5.0,
                price: 11.5,
            }],
            None,
        )
        .unwrap()
}

#[test]
fn selection_set_keeps_live_ids_with_the_first_as_primary() {
    let mut chart = settled_chart();
    let trend = add_trend(&mut chart);
    let rect = add_rectangle(&mut chart, 1.0, 10.0);
    let text = add_text(&mut chart);

    assert!(chart.set_selected_drawings(&[rect, 9_999, trend, rect]));
    assert_eq!(chart.selected_drawing(), Some(rect));
    let mut expected = vec![trend, rect];
    expected.sort_unstable();
    assert_eq!(chart.selected_drawings(), expected.as_slice());
    assert!(chart.is_drawing_selected(trend));
    assert!(!chart.is_drawing_selected(text));

    // Selecting one drawing replaces the set; clearing drops every member.
    chart.set_selected_drawing(Some(text));
    assert_eq!(chart.selected_drawings(), &[text]);
    chart.set_selected_drawings(&[trend, rect]);
    chart.set_selected_drawing(None);
    assert!(chart.selected_drawings().is_empty());
    assert_eq!(chart.selected_drawing(), None);

    // Removing a member through any path keeps the set consistent.
    chart.set_selected_drawings(&[trend, rect]);
    assert!(chart.remove_drawing(trend));
    assert_eq!(chart.selected_drawings(), &[rect]);
    assert_eq!(chart.selected_drawing(), Some(rect));
}

#[test]
fn every_selected_drawing_paints_its_handles() {
    let mut chart = settled_chart();
    let trend = add_trend(&mut chart);
    let rect = add_rectangle(&mut chart, 1.0, 10.0);
    // Handles are round rects; a lone selected line also shows its text prompt, which a
    // multi-selection omits, so only handles are counted.
    let handles = |chart: &mut ChartEngine| {
        chart.build_frame().panes[0]
            .main
            .iter()
            .filter(|prim| matches!(prim, Prim::RoundRect { .. }))
            .count()
    };
    let idle = handles(&mut chart);
    chart.set_selected_drawing(Some(trend));
    let one = handles(&mut chart) - idle;
    assert!(one > 0);
    chart.set_selected_drawing(Some(rect));
    let other = handles(&mut chart) - idle;
    assert!(other > 0);
    chart.set_selected_drawings(&[trend, rect]);
    assert_eq!(handles(&mut chart), idle + one + other);
}

#[test]
fn removing_the_selection_is_one_undo_step_that_restores_it_selected() {
    let mut chart = settled_chart();
    let trend = add_trend(&mut chart);
    let rect = add_rectangle(&mut chart, 1.0, 10.0);
    let text = add_text(&mut chart);
    let before = chart.drawings().to_vec();

    chart.set_selected_drawings(&[trend, text]);
    assert_eq!(chart.remove_selected_drawings(), 2);
    assert_eq!(
        chart.drawings().iter().map(|d| d.id).collect::<Vec<_>>(),
        vec![rect]
    );
    assert!(chart.selected_drawings().is_empty());

    assert!(chart.undo());
    assert_eq!(chart.drawings(), before.as_slice());
    let mut expected = vec![trend, text];
    expected.sort_unstable();
    assert_eq!(chart.selected_drawings(), expected.as_slice());

    assert!(chart.redo());
    assert_eq!(chart.drawings().len(), 1);
    assert!(chart.undo());
    assert_eq!(chart.drawings(), before.as_slice());

    assert_eq!(chart.remove_drawings(&[rect, 9_999]), 1);
    assert!(chart.undo());
    assert_eq!(chart.drawings(), before.as_slice());
}

#[test]
fn a_selection_style_patch_reaches_only_drawings_that_have_each_setting() {
    let mut chart = settled_chart();
    let trend = add_trend(&mut chart);
    let rect = add_rectangle(&mut chart, 1.0, 10.0);
    let text = add_text(&mut chart);
    let before = chart.drawings().to_vec();
    let has = |id: DrawingId, chart: &ChartEngine, name: &str| {
        crate::drawing_contract::drawing_property_schema(
            chart.drawing(id).unwrap().kind,
            crate::ChartLanguage::English,
        )
        .properties
        .iter()
        .any(|property| property.name == name)
    };
    assert!(has(trend, &chart, "extend_right"));
    assert!(!has(text, &chart, "width"));

    chart.set_selected_drawings(&[trend, rect, text]);
    let patch = r##"{"width":4,"extend_right":true}"##;
    let accepting = [trend, rect, text]
        .into_iter()
        .filter(|&id| has(id, &chart, "width") || has(id, &chart, "extend_right"))
        .count();
    assert_eq!(chart.apply_selected_drawings_options(patch), accepting);
    assert_eq!(chart.drawing(trend).unwrap().width, 4.0);
    assert!(chart.drawing(trend).unwrap().extend_right);
    assert_eq!(chart.drawing(rect).unwrap().width, 4.0);
    assert_eq!(
        chart.drawing(rect).unwrap().extend_right,
        has(rect, &chart, "extend_right")
    );
    assert_eq!(chart.drawing(text), before.iter().find(|d| d.id == text));

    // Unselected drawings never change, and the whole edit is one undo step.
    assert!(chart.undo());
    assert_eq!(chart.drawings(), before.as_slice());
    assert!(chart.redo());
    assert_eq!(chart.drawing(trend).unwrap().width, 4.0);

    assert_eq!(chart.apply_selected_drawings_options("not json"), 0);
    assert_eq!(chart.apply_selected_drawings_options(r#"{"unknown":1}"#), 0);
}

#[test]
fn a_selection_options_edit_session_commits_as_one_undo_step() {
    let mut chart = settled_chart();
    let trend = add_trend(&mut chart);
    let rect = add_rectangle(&mut chart, 1.0, 10.0);
    let before = chart.drawings().to_vec();
    chart.set_selected_drawings(&[trend, rect]);

    assert!(chart.begin_selected_drawings_options_edit());
    for color in ["#ff0000", "#00ff00", "#0000ff"] {
        let patch = serde_json::json!({ "color": color }).to_string();
        assert_eq!(chart.apply_selected_drawings_options(&patch), 2);
    }
    assert!(chart.cancel_drawing_options_edit());
    assert_eq!(chart.drawings(), before.as_slice());

    assert!(chart.begin_selected_drawings_options_edit());
    for color in ["#ff0000", "#0000ff"] {
        let patch = serde_json::json!({ "color": color }).to_string();
        assert_eq!(chart.apply_selected_drawings_options(&patch), 2);
    }
    assert!(chart.commit_drawing_options_edit());
    assert!(
        chart
            .drawings()
            .iter()
            .all(|drawing| drawing.color == "#0000ff")
    );
    assert!(chart.undo());
    assert_eq!(chart.drawings(), before.as_slice());
    assert!(chart.undo());
    assert_eq!(
        chart.drawings().len(),
        1,
        "the session recorded exactly one step"
    );
}

#[test]
fn locking_hiding_and_cloning_the_selection_are_single_undo_steps() {
    let mut chart = settled_chart();
    let trend = add_trend(&mut chart);
    let rect = add_rectangle(&mut chart, 1.0, 10.0);
    let text = add_text(&mut chart);
    let before = chart.drawings().to_vec();
    chart.set_selected_drawings(&[trend, rect]);

    assert_eq!(chart.set_selected_drawings_locked(true), 2);
    assert!(chart.drawing(trend).unwrap().locked && chart.drawing(rect).unwrap().locked);
    assert!(!chart.drawing(text).unwrap().locked);
    assert!(chart.undo());
    assert_eq!(chart.drawings(), before.as_slice());

    assert_eq!(chart.set_selected_drawings_visibility(false), 2);
    assert!(!chart.drawing(trend).unwrap().visible && !chart.drawing(rect).unwrap().visible);
    assert!(chart.undo());
    assert_eq!(chart.drawings(), before.as_slice());

    let copies = chart.clone_selected_drawings(1.0, 0.5);
    assert_eq!(copies.len(), 2);
    assert_eq!(chart.drawings().len(), 5);
    let mut selected = copies.clone();
    selected.sort_unstable();
    assert_eq!(chart.selected_drawings(), selected.as_slice());
    for (copy, source) in copies.iter().zip([trend, rect]) {
        let copy = chart.drawing(*copy).unwrap();
        let source = chart.drawing(source).unwrap();
        assert_eq!(copy.kind, source.kind);
        for (moved, original) in copy.points.iter().zip(&source.points) {
            assert_eq!(moved.logical, original.logical + 1.0);
            assert_eq!(moved.price, original.price + 0.5);
        }
    }
    assert!(chart.undo());
    assert_eq!(chart.drawings(), before.as_slice());
    assert!(chart.clone_selected_drawings(f64::NAN, 0.0).is_empty());
}

fn painted_drawings(chart: &mut ChartEngine) -> Vec<DrawingId> {
    chart.build_frame();
    chart
        .frame_drawing_segments(0)
        .iter()
        .filter_map(|segment| segment.drawing_id)
        .collect()
}

#[test]
fn the_hidden_drawing_layer_paints_hits_and_selects_nothing_and_keeps_each_drawing_visibility() {
    let mut chart = settled_chart();
    let trend = add_trend(&mut chart);
    let rect = add_rectangle(&mut chart, 1.0, 10.0);
    assert!(chart.set_drawing_visibility(rect, false));
    chart.set_selected_drawings(&[trend]);
    chart.set_hovered_drawing(Some(trend));
    assert_eq!(painted_drawings(&mut chart), vec![trend]);
    let (x, y) = chart.drawing_point_to_coordinate(trend, 0).unwrap();
    assert!(chart.hit_test_drawing(x, y).is_some());
    let document = chart.drawings().to_vec();
    let (revision, sync_revision) = (chart.drawing_revision(), chart.drawing_sync_revision);

    assert!(chart.set_drawings_hidden(true));
    assert!(
        !chart.set_drawings_hidden(true),
        "an unchanged switch reports no change"
    );
    assert!(chart.drawings_hidden());
    assert!(chart.selected_drawings().is_empty() && chart.selected_drawing().is_none());
    assert_eq!(chart.hovered_drawing(), None);
    assert!(painted_drawings(&mut chart).is_empty());
    assert!(chart.hit_test_drawing(x, y).is_none());
    assert!(!chart.select_drawing_at(x, y));
    assert!(!chart.set_selected_drawings(&[trend]));
    chart.set_selected_drawing(Some(trend));
    chart.set_hovered_drawing(Some(trend));
    assert!(chart.selected_drawings().is_empty() && chart.hovered_drawing().is_none());
    assert!(!chart.drawing_is_visible(trend));
    assert!(!chart.drawing_drag_start_at(x, y));

    // View state only: the document, its revisions, and the history are untouched.
    assert_eq!(chart.drawings(), document.as_slice());
    assert_eq!(chart.drawing_revision(), revision);
    assert_eq!(chart.drawing_sync_revision, sync_revision);
    assert!(chart.undo(), "undo reaches the earlier per-drawing hide");
    assert!(chart.drawing(rect).unwrap().visible);
    assert!(chart.drawings_hidden(), "undo never toggles the layer");
    assert!(chart.redo());

    assert!(chart.set_drawings_hidden(false));
    assert_eq!(
        painted_drawings(&mut chart),
        vec![trend],
        "a drawing hidden on its own stays hidden when the layer shows again"
    );
    assert!(chart.hit_test_drawing(x, y).is_some());
}

#[test]
fn hiding_the_drawing_layer_cancels_creation_and_arming_a_tool_shows_it() {
    let mut chart = settled_chart();
    assert!(chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None));
    assert!(chart.drawing_create_begin(DrawingKind::TrendLine, None));
    let (x, y) = (x_at(&chart, 2.0), y_at(&chart, 11.0));
    chart.drawing_create_click(x, y, DrawingModifiers::default());
    assert!(chart.pending_drawing().is_some());

    assert!(chart.set_drawings_hidden(true));
    assert_eq!(chart.active_drawing_tool(), None);
    assert!(chart.pending_drawing().is_none());
    assert!(chart.drawings().is_empty());

    assert!(chart.set_drawing_tool(Some(DrawingKind::Rectangle), None, None));
    assert!(
        !chart.drawings_hidden(),
        "starting a drawing never draws invisibly"
    );
    assert!(chart.set_drawings_hidden(true));
    assert!(chart.set_drawing_tool(None, None, None));
    assert!(
        chart.drawings_hidden(),
        "disarming leaves the layer as it is"
    );
    assert!(chart.drawing_create_begin(DrawingKind::TrendLine, None));
    assert!(!chart.drawings_hidden());
}

#[test]
fn showing_hidden_drawings_is_one_undo_step_and_counts_only_drawings_hidden_on_their_own() {
    let mut chart = settled_chart();
    let trend = add_trend(&mut chart);
    let rect = add_rectangle(&mut chart, 1.0, 10.0);
    let third = add_rectangle(&mut chart, 5.0, 11.0);
    assert_eq!(chart.hidden_drawing_count(), 0);
    assert_eq!(chart.show_hidden_drawings(), 0);
    chart.set_selected_drawings(&[trend, rect]);
    assert_eq!(chart.set_selected_drawings_visibility(false), 2);
    assert!(chart.set_drawings_hidden(true));
    assert_eq!(
        chart.hidden_drawing_count(),
        2,
        "the layer switch is not counted"
    );

    let (revision, sync_revision) = (chart.drawing_revision(), chart.drawing_sync_revision);
    assert_eq!(chart.show_hidden_drawings(), 2);
    assert_eq!(chart.hidden_drawing_count(), 0);
    assert!(chart.drawings_hidden(), "the layer switch is separate");
    assert!(chart.drawing_revision() > revision);
    assert_ne!(chart.drawing_sync_revision, sync_revision);
    assert!(chart.set_drawings_hidden(false));
    assert_eq!(painted_drawings(&mut chart), vec![trend, rect, third]);

    assert!(chart.undo());
    assert_eq!(
        chart.hidden_drawing_count(),
        2,
        "one undo restores every hidden drawing"
    );
    assert_eq!(painted_drawings(&mut chart), vec![third]);
}

#[test]
fn a_selection_box_selects_every_drawing_it_touches() {
    let mut chart = settled_chart();
    let trend = add_trend(&mut chart);
    let rect = add_rectangle(&mut chart, 0.5, 12.5);
    let far = add_rectangle(&mut chart, 7.5, 10.0);

    // A box crossing only the trend line's middle and the rectangle's edge picks both.
    let (left, right) = (x_at(&chart, 2.0), x_at(&chart, 5.0));
    let (top, bottom) = (y_at(&chart, 13.0), y_at(&chart, 11.0));
    let rects = |chart: &mut ChartEngine| {
        chart.build_frame().panes[0]
            .main
            .iter()
            .filter(|prim| matches!(prim, Prim::Rect { .. } | Prim::RectFrame { .. }))
            .count()
    };
    let closed = rects(&mut chart);
    assert!(chart.begin_drawing_marquee(left, top));
    chart.update_drawing_marquee(right, bottom);
    assert_eq!(
        rects(&mut chart),
        closed + 2,
        "the open box paints a fill and an edge"
    );
    assert!(chart.finish_drawing_marquee());
    let mut expected = vec![trend, rect];
    expected.sort_unstable();
    assert_eq!(chart.selected_drawings(), expected.as_slice());
    assert!(!chart.is_drawing_selected(far));

    // An empty box clears the selection; a cancelled box keeps it.
    chart.set_selected_drawings(&[far]);
    assert!(chart.begin_drawing_marquee(left, top));
    chart.update_drawing_marquee(right, bottom);
    assert!(chart.cancel_drawing_marquee());
    assert_eq!(chart.selected_drawings(), &[far]);
    let (x, y) = (x_at(&chart, 5.0), y_at(&chart, 10.2));
    assert!(chart.begin_drawing_marquee(x, y));
    chart.update_drawing_marquee(x + 4.0, y + 4.0);
    assert!(chart.finish_drawing_marquee());
    assert!(chart.selected_drawings().is_empty());
}
