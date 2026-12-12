//! External host smoke test. Test and benchmark features stay out of the Charts workspace.
use aeris_charts_engine::{ChartEngine, ChartFrame};
use aeris_charts_render_gpui::{
    AerisViewport, GpuiChartRenderer, GpuiFrameMetrics, PreparedAerisFrame,
    backend::measure_text,
    fixtures,
    input::{GpuiChartInput, install_text_metrics},
};
use anyhow::Result;
use gpui::{
    App, AppContext, Context, DevicePixels, HeadlessAppContext, IntoElement, PlatformAtlas,
    PlatformHeadlessRenderer, Render, Scene, Size, Styled, Window, canvas, px, size,
};
use image::RgbaImage;
use std::sync::Arc;

// Measure the same scene with its own atlas. Never include screenshot readback in GPU timings.
struct Measured(Box<dyn PlatformHeadlessRenderer>);
impl PlatformHeadlessRenderer for Measured {
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.0.sprite_atlas()
    }
    fn render_scene(&mut self, scene: &Scene, size: Size<DevicePixels>) -> Result<()> {
        self.0.render_scene(scene, size)
    }
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> Result<RgbaImage> {
        self.render_scene(scene, size)?;
        match self.0.take_gpu_stats() {
            Ok(stats) => println!(
                "GPU {:?}, vertex {:?}, fragment {:?}",
                stats.frame_times,
                stats.vertex_shader_invocations,
                stats.fragment_shader_invocations
            ),
            Err(e) if e.is::<gpui::GpuStatsUnsupported>() => println!("GPU counters unavailable"),
            Err(e) => return Err(e),
        }
        self.0.render_scene_to_image(scene, size)
    }
}
struct Chart {
    engine: ChartEngine,
    frame: ChartFrame,
    overlay: fixtures::Fixture,
    image_ready: bool,
    renderer: GpuiChartRenderer,
    plan: Option<GpuiFrameMetrics>,
    clipped: bool,
    retained: bool,
    replays: u32,
    force_clean: bool,
    input: GpuiChartInput,
}
impl Render for Chart {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let clip = self.clipped.then_some(gpui::ContentMask {
            bounds: gpui::Bounds::new(gpui::point(px(31.), px(23.)), size(px(285.), px(192.))),
        });
        let chart = cx.entity();
        let prepaint = chart.clone();
        canvas(
            move |bounds, window, cx| {
                window.with_content_mask(clip, |window| {
                    prepaint.update(cx, |chart: &mut Chart, cx| {
                        chart.input.set_canvas_bounds(bounds);
                        let dpr = f64::from(window.scale_factor());
                        if chart.frame.pixel_ratio != dpr {
                            chart.engine.dpr = dpr;
                            chart.overlay = fixtures::scaled_colored_image(window.scale_factor());
                            chart.renderer.invalidate_caches();
                            chart.engine.recompute_layout_with_measure(
                                true,
                                |_, _| 48.,
                                |_, _| 48.,
                            );
                            chart.engine.fit_content();
                            chart.plan = None;
                            chart.force_clean = false;
                            chart.frame = chart.engine.build_frame();
                        }
                        chart.retained.then(|| {
                            let frame =
                                PreparedAerisFrame::from_engine(&chart.frame, &chart.engine)
                                    .with_axis(&chart.overlay.prims, &chart.overlay.points);
                            chart
                                .renderer
                                .prepaint_frame(&frame, bounds, window, cx)
                                .unwrap()
                        })
                    })
                })
            },
            move |_, retained, window, cx| {
                window.with_content_mask(clip, |window| {
                    chart.update(cx, |chart: &mut Chart, cx| {
                        let frame = PreparedAerisFrame::from_engine(&chart.frame, &chart.engine)
                            .with_axis(&chart.overlay.prims, &chart.overlay.points);
                        let area = AerisViewport::new(0., 0., 480., 300.);
                        let scale = window.scale_factor();
                        let metrics = if let Some(retained) = retained {
                            Ok(chart.renderer.paint_prepainted(retained, window, cx))
                        } else if chart.force_clean {
                            chart.renderer.paint_frame(&frame, area, scale, window, cx)
                        } else {
                            let plan = *chart.plan.get_or_insert_with(|| {
                                chart
                                    .renderer
                                    .plan_frame(&frame, scale)
                                    .expect("valid frame scale")
                            });
                            chart
                                .renderer
                                .paint_planned_frame(&frame, area, scale, window, cx, plan)
                        }
                        .expect("paint chart");
                        chart.replays = metrics.geometry_replays;
                        assert!(metrics.ops > 100);
                        assert_eq!(metrics.image_paint_failures, 0);
                        assert_eq!(metrics.image_runs_painted, 1);
                        assert_eq!(metrics.image_cache_bytes, 16);
                        assert_eq!(
                            metrics.image_upload_bytes,
                            if chart.image_ready { 0 } else { 16 }
                        );
                        chart.image_ready = true;
                        assert_eq!(metrics.glyph_paint_failures, 0);
                        assert_eq!(metrics.image_release_failures, 0);
                    })
                });
            },
        )
        .size_full()
    }
}
fn main() -> Result<()> {
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(()),
        || {
            let renderer =
                gpui_platform::current_headless_renderer()?.expect("desktop GPU required");
            Ok(Some(Box::new(Measured(renderer))))
        },
    );
    let handle = app.open_window(size(px(480.), px(300.)), |window, cx: &mut App| {
        let mut engine =
            fixtures::dense_indicator_chart(400, 480., 300., f64::from(window.scale_factor()));
        install_text_metrics(&mut engine, window);
        for label in ["₹12,345.67", "€−123.45", "価格 👋", "AΩ中"] {
            let metrics = measure_text(window, label, "system-ui", 14., 400, false);
            assert!(metrics.width > 0. && metrics.width.is_finite());
        }
        engine.recompute_layout_with_measure(true, |_, _| 48., |_, _| 48.);
        engine.fit_content();
        let frame = engine.build_frame();
        cx.new(|_| Chart {
            engine,
            frame,
            overlay: fixtures::scaled_colored_image(window.scale_factor()),
            image_ready: false,
            renderer: GpuiChartRenderer::new(),
            plan: None,
            clipped: false,
            retained: false,
            replays: 0,
            force_clean: false,
            input: GpuiChartInput::default(),
        })
    })?;
    let draw = |app: &mut HeadlessAppContext| -> Result<RgbaImage> {
        app.update_window(handle.into(), |_, window, cx| {
            window.draw(cx).clear(cx);
        })?;
        app.capture_screenshot(handle.into())
    };
    for (scale, width, height) in [
        (2.0, 960, 600),
        (1.5, 720, 450),
        (1.25, 600, 375),
        (1.0, 480, 300),
    ] {
        handle.update(&mut app, |chart, _, _| chart.retained = false)?;
        app.simulate_window_scale_factor_change(handle.into(), scale);
        println!("DPR {scale}");
        let first = draw(&mut app)?;
        assert_eq!(first.dimensions(), (width, height));
        assert!(first.pixels().any(|p| p != first.get_pixel(0, 0)));
        let replay = draw(&mut app)?;
        handle.update(&mut app, |chart, _, _| {
            chart.renderer.invalidate_caches();
            chart.frame = chart.engine.build_frame();
            chart.force_clean = true;
        })?;
        let clean = draw(&mut app)?;
        assert!(
            first == replay && replay == clean,
            "retained and rebuilt chart pixels differ"
        );
        handle.update(&mut app, |chart, _, _| {
            chart.retained = true;
        })?;
        assert!(
            draw(&mut app)? == clean,
            "cached view changed initial pixels"
        );
        assert!(draw(&mut app)? == clean, "scene replay changed pixels");
        handle.update(&mut app, |chart, _, _| {
            assert!(chart.replays > 0, "must exercise native GPUI replay");
            chart.input.mouse_move(
                &mut chart.engine,
                &gpui::MouseMoveEvent {
                    position: gpui::point(px(200.), px(120.)),
                    ..Default::default()
                },
            );
            chart.frame = chart.engine.build_frame();
        })?;
        let hover = draw(&mut app)?;
        assert!(hover != clean, "crosshair must repaint");
        handle.update(&mut app, |chart, _, _| {
            assert!(chart.replays > 0, "hover should replay stable geometry");
            chart.retained = false;
        })?;
        assert!(draw(&mut app)? == hover, "hover must match full paint");
        handle.update(&mut app, |chart, _, _| chart.retained = true)?;
        handle.update(&mut app, |chart, _, _| {
            chart.input.hover_changed(&mut chart.engine, false);
            chart.frame = chart.engine.build_frame();
        })?;
        assert!(draw(&mut app)? == clean, "hover exit must restore chart");
    }
    let mut previous = draw(&mut app)?;
    handle.update(&mut app, |chart, _, _| chart.clipped = true)?;
    let clipped = draw(&mut app)?;
    assert!(clipped != previous, "ancestor mask must clip the chart");
    assert!(clipped == draw(&mut app)?, "cached view lost its clip");
    handle.update(&mut app, |chart, _, _| {
        assert!(chart.replays > 0);
        chart.retained = false;
    })?;
    assert!(
        clipped == draw(&mut app)?,
        "clip change left stale geometry"
    );
    handle.update(&mut app, |chart, _, _| {
        chart.retained = true;
        chart.clipped = false;
    })?;
    assert!(previous == draw(&mut app)?);
    for (label, from, to) in [
        ("zoom", 100., 299.),
        ("pan", 200., 399.),
        ("append", 201., 400.),
    ] {
        println!("{label}");
        handle.update(&mut app, |chart, _, _| {
            if label == "append" {
                assert!(chart.engine.update_series_bar(
                    0,
                    1_700_000_000. + 400. * 3600.,
                    [100., 102., 99., 101.]
                ));
            }
            chart.engine.set_visible_logical_range(from, to);
            chart.frame = chart.engine.build_frame();
            chart.plan = None;
            chart.force_clean = false;
        })?;
        let changed = draw(&mut app)?;
        assert!(changed != previous, "{label} must update pixels");
        assert!(changed == draw(&mut app)?, "{label} replay changed pixels");
        handle.update(&mut app, |chart, _, _| {
            assert!(chart.replays > 0);
            chart.retained = false;
            chart.force_clean = true;
        })?;
        assert!(changed == draw(&mut app)?, "{label} stale scene");
        handle.update(&mut app, |chart, _, _| chart.retained = true)?;
        // Prime the GPUI cache immediately before the next mutation.
        assert!(changed == draw(&mut app)?);
        previous = changed;
    }
    Ok(())
}
