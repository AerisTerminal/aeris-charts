import { test, expect } from "@playwright/test";

async function open_demo(page, url = "/") {
  await page.goto(url);
  await page.waitForFunction(() => window.__chart?.backend?.() !== undefined && window.__demo_catalogs !== undefined);
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
}

for (const [backend, url] of [
  ["webgpu", "/"],
  ["canvas2d", "/?backend=canvas2d&forceFallbackAdapter=1"],
]) {
  test(`${backend} interactive demo preserves engine defaults`, async ({ page }) => {
    await open_demo(page, url);
    const state = await page.evaluate(async () => {
      const api = await import("../dist/aeris_charts_financial.js");
      const host = document.createElement("div");
      Object.assign(host.style, { position: "fixed", width: "320px", height: "180px", left: "-10000px", top: "0" });
      document.body.appendChild(host);
      const scratch = await api.create_chart(host, { autoSize: true, backend: "canvas2d" });
      const scratch_series = scratch.add_series("candlestick");
      const result = {
        actual_chart: window.__chart.options(),
        expected_chart: scratch.options(),
        actual_series: window.__main.options(),
        expected_series: scratch_series.options(),
      };
      scratch.remove();
      host.remove();
      return result;
    });
    expect(state.actual_chart).toEqual(state.expected_chart);
    expect(state.actual_series).toEqual(state.expected_series);
    expect(state.actual_chart.grid.vertLines).toMatchObject({ visible: false, style: 2 });
    expect(state.actual_chart.grid.horzLines).toMatchObject({ visible: false, style: 2 });
    expect(state.actual_series).toMatchObject({ title: "", countdown_visible: true });
  });
}

test("design tokens and chart theme projections match the supplied light/dark palette", async ({ page }) => {
  const read = async (theme) => {
    await open_demo(page, `/?theme=${theme}&backend=canvas2d&forceFallbackAdapter=1`);
    return page.evaluate(async (name) => {
      const { theme_palette } = await import("../dist/aeris_charts_financial.js");
      const css = getComputedStyle(document.documentElement);
      const token = (name) => css.getPropertyValue(name).trim().toLowerCase();
      const resolvedColor = (value) => {
        const probe = document.createElement("div");
        probe.style.backgroundColor = value;
        document.body.appendChild(probe);
        const color = getComputedStyle(probe).backgroundColor;
        probe.remove();
        return color;
      };
      const expected_disabled_mix = name === "dark" ? "35%" : "30%";
      const expected_disabled_foreground = name === "dark" ? "white" : "var(--surface-primary)";
      const options = window.__chart.options();
      return {
        css: {
          surface: token("--surface-primary"),
          text_default: token("--text-default"),
          text_secondary: token("--text-secondary"),
          text_muted: token("--text-tertiary"),
          primary: token("--accent"),
          primary_hover_matches: resolvedColor("var(--accent-hover)")
            === resolvedColor("color-mix(in srgb, var(--accent) 80%, transparent)"),
          primary_disabled_matches: resolvedColor("var(--accent-disabled)")
            === resolvedColor(`color-mix(in srgb, var(--accent) ${expected_disabled_mix}, var(--surface-primary))`),
          primary_disabled_foreground_matches: resolvedColor("var(--accent-disabled-foreground)")
            === resolvedColor(`color-mix(in srgb, var(--accent) 65%, ${expected_disabled_foreground})`),
          primary_subtle_matches: resolvedColor("var(--accent-subtle)")
            === resolvedColor(`color-mix(in srgb, var(--accent) ${name === "dark" ? "22%" : "12%"}, var(--surface-primary))`),
          primary_foreground: token("--text-inverse"),
          button_inverse_bg: token("--button-inverse-bg"),
          grid: token("--border-divider"),
        },
        palette: theme_palette(name),
        chart: {
          background: options.layout.background.color,
          text: options.layout.textColor,
          muted_text: options.layout.mutedTextColor,
          border: options.rightPriceScale.borderColor,
          grid: options.grid.vertLines.color,
          crosshair: options.crosshair.vertLine.color,
          crosshair_label: options.crosshair.vertLine.labelBackgroundColor,
          bullish: options.layout.bullishColor,
          bearish: options.layout.bearishColor,
        },
      };
    }, theme);
  };

  const light = await read("light");
  expect(light.css).toEqual({
    surface: "#ffffff",
    text_default: "#262521",
    text_secondary: "#707776",
    text_muted: "#999999",
    primary: "#0066ff",
    primary_hover_matches: true,
    primary_disabled_matches: true,
    primary_disabled_foreground_matches: true,
    primary_subtle_matches: true,
    primary_foreground: "#ffffff",
    button_inverse_bg: "#0b110d",
    grid: "#dddddd",
  });
  expect(light.palette).toMatchObject({
    surface_primary: "#ffffff",
    text_default: "#262521",
    text_secondary: "#707776",
    accent: "#0066ff",
    text_inverse: "#ffffff",
    accent_active: "#0050b2",
    border_primary: "#e5e6e8",
    border_divider: "#dddddd",
    positive: "#55b891",
    negative: "#b95d6f",
  });
  expect(light.chart).toEqual({
    background: "#ffffff",
    text: "#262521",
    muted_text: "#707776",
    border: "#e5e6e8",
    grid: "#dddddd",
    crosshair: "#cfd3d6",
    crosshair_label: "#0b110d",
    bullish: "#55b891",
    bearish: "#b95d6f",
  });

  const dark = await read("dark");
  expect(dark.css).toEqual({
    surface: "#000000",
    text_default: "#c1c1c1",
    text_secondary: "#aaaaaa",
    text_muted: "#777777",
    primary: "#0066ff",
    primary_hover_matches: true,
    primary_disabled_matches: true,
    primary_disabled_foreground_matches: true,
    primary_subtle_matches: true,
    primary_foreground: "#ffffff",
    button_inverse_bg: "#ffffff",
    grid: "#222222",
  });
  expect(dark.palette).toMatchObject({
    surface_primary: "#000000",
    text_default: "#c1c1c1",
    text_secondary: "#aaaaaa",
    accent: "#0066ff",
    text_inverse: "#ffffff",
    accent_active: "#0050b2",
    border_primary: "#333333",
    border_divider: "#222222",
    positive: "#55b891",
    negative: "#b95d6f",
  });
  expect(dark.chart).toEqual({
    background: "#000000",
    text: "#c1c1c1",
    muted_text: "#aaaaaa",
    border: "#333333",
    grid: "#222222",
    crosshair: "#444444",
    crosshair_label: "#2e2e2e",
    bullish: "#55b891",
    bearish: "#b95d6f",
  });
});

test("style reset follows a live theme switch and restores semantic series defaults", async ({ page }) => {
  await open_demo(page, "/?theme=dark&backend=canvas2d&forceFallbackAdapter=1");
  const state = await page.evaluate(async () => {
    const api = await import("../dist/aeris_charts_financial.js");
    const chart = window.__chart;
    const series = window.__main;

    chart.apply_options(api.theme_options("light"));
    chart.apply_options({
      layout: { background: { type: "solid", color: "#123456" }, fontSize: 19 },
      grid: { vertLines: { color: "#abcdef", visible: false } },
      rightPriceScale: { borderColor: "#abcdef", textColor: "#abcdef" },
    });
    series.apply_options({ up_color: "#ff00ff", down_color: "#00ffff", line_width: 7 });

    chart.reset_style_to_defaults();
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));

    return {
      palette: api.theme_palette("light"),
      chart: chart.options(),
      series: series.options(),
    };
  });

  expect(state.chart.layout.background.color).toBe(state.palette.surface_primary);
  expect(state.chart.layout.textColor).toBe(state.palette.text_default);
  expect(state.chart.layout.fontSize).toBe(12);
  expect(state.chart.grid.vertLines).toMatchObject({ color: state.palette.border_divider, visible: false, style: 2 });
  expect(state.chart.rightPriceScale.borderColor).toBe(state.palette.border_primary);
  expect(state.chart.rightPriceScale.textColor).toBeNull();
  expect(state.series.up_color).toBe("");
  expect(state.series.down_color).toBe("");
  // Aeris line/area default: 2 CSS px, matching indicator lines.
  expect(state.series.line_width).toBe(2);
});

test("charts never inject product attribution chrome", async ({ page }) => {
  await open_demo(page);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    const before = document.querySelectorAll(".aeris_charts-attribution-logo").length;
    chart.apply_options({
      layout: {
        // Legacy callers may still send this key at runtime. It must remain inert.
        attributionLogo: true,
        background: { type: "solid", color: "#ffffff" },
        textColor: "#141414",
      },
    });
    chart.add_pane(true);
    chart.render();
    const after = document.querySelectorAll(".aeris_charts-attribution-logo").length;
    chart.remove_pane(chart.panes().length - 1);
    return { before, after, layout: chart.options().layout };
  });

  expect(result.before).toBe(0);
  expect(result.after).toBe(0);
  expect(result.layout.attributionLogo).toBeUndefined();
});

test("demo controls have readable headings and usable desktop and phone targets", async ({ page }) => {
  await open_demo(page);
  await expect(page.locator("#feature_lab_group h2")).toHaveText("Feature lab");
  await page.click('#tool_rail [data-panel-target="lab"]');
  for (const selector of ["#theme_toggle", "#inspector_toggle", "#feature_search", "#feature_filters button"]) {
    const sizes = await page.locator(selector).evaluateAll((elements) => elements.map((element) => {
      const rect = element.getBoundingClientRect();
      return { width: rect.width, height: rect.height };
    }));
    for (const size of sizes) {
      expect(size.width).toBeGreaterThanOrEqual(40);
      expect(size.height).toBeGreaterThanOrEqual(40);
    }
  }
  await page.setViewportSize({ width: 360, height: 780 });
  await page.locator("#inspector_toggle").click();
  await expect(page.locator("#inspector")).toHaveAttribute("data-open", "true");
  expect(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth)).toBe(false);
  const target = await page.locator("#theme_toggle").boundingBox();
  expect(target.width).toBeGreaterThanOrEqual(44);
  expect(target.height).toBeGreaterThanOrEqual(44);
  expect(await page.locator("#chart_wrap").evaluate((element) => element.inert)).toBe(true);
  await page.keyboard.press("Escape");
  await expect(page.locator("#inspector")).toHaveAttribute("data-open", "false");
  await expect(page.locator("#inspector_toggle")).toBeFocused();
  expect(await page.locator("#chart_wrap").evaluate((element) => element.inert)).toBe(false);
  expect(await page.locator("#inspector").evaluate((element) => element.inert)).toBe(true);
});

test("section navigation leaves the chart in place and reduced motion removes shell transitions", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await open_demo(page);
  const chart = await page.locator("#chart_wrap").boundingBox();
  await expect(page.locator("#overlays_group")).toBeVisible();
  await expect(page.locator("#drawings_group")).toBeHidden();
  await page.locator('#tool_rail [data-panel-target="drawings"]').click();
  await expect(page.locator("#control_jump")).toHaveValue("drawings");
  await expect(page.locator("#panel_title")).toHaveText("Drawings");
  await expect(page.locator("#drawings_group h2")).toBeInViewport();
  await expect(page.locator("#overlays_group")).toBeHidden();
  await page.locator("#control_jump").selectOption("series");
  await expect(page.locator('#tool_rail [data-panel-target="series"]')).toHaveAttribute("aria-current", "true");
  await expect(page.locator("#type_group h2")).toBeInViewport();
  await expect(page.locator("#drawings_group")).toBeHidden();
  expect(await page.locator("#chart_wrap").boundingBox()).toEqual(chart);
  await page.locator("#theme_toggle").click();
  // The shared stylesheet sets a tiny !important duration for reduced motion;
  // the shell disables transition properties entirely, so no animation is created.
  const animations = await page.locator("#theme_toggle [data-theme-icon]").evaluateAll((icons) =>
    icons.map((icon) => icon.getAnimations().length));
  expect(animations).toEqual([0, 0]);
});

test("demo shell is responsive, icon-led, and has no horizontal control ribbon", async ({ page }) => {
  await open_demo(page);
  const layout = await page.evaluate(() => ({
    page_overflow: document.documentElement.scrollWidth > document.documentElement.clientWidth,
    controls_overflow: document.getElementById("controls_strip").scrollWidth > document.getElementById("controls_strip").clientWidth,
    chart_width: document.getElementById("chart_wrap").getBoundingClientRect().width,
    inspector_width: document.getElementById("inspector").getBoundingClientRect().width,
    icons: document.querySelectorAll("[data-icon] svg").length,
  }));
  expect(layout.page_overflow).toBe(false);
  expect(layout.controls_overflow).toBe(false);
  expect(layout.chart_width).toBeGreaterThan(700);
  expect(layout.inspector_width).toBeGreaterThanOrEqual(300);
  expect(layout.icons).toBeGreaterThan(20);
  await expect(page.locator("#theme_toggle")).toBeVisible();
  await expect(page.locator("#inspector_toggle")).toBeVisible();
});

test("canonical series stay in Series while feature lab contains only composable scenarios", async ({ page }) => {
  await open_demo(page);
  await expect(page.locator("#series_grid .feature-card")).toHaveCount(15);
  await expect(page.locator("#feature_grid .feature-card")).toHaveCount(16);
  expect(await page.locator('input[name="series"]').evaluateAll((radios) => radios.map((radio) => radio.value))).toEqual([
    "candlestick", "hollow_candlestick", "bar", "line", "line_markers", "area", "histogram", "baseline",
  ]);
  await page.click('#tool_rail [data-panel-target="series"]');
  await expect(page.locator('#series_grid [data-series-id="footprint"]')).toBeVisible();
  await expect(page.locator('#series_grid [data-series-id="heatmap-standalone"]')).toBeVisible();
  await expect(page.locator('#series_grid [data-series-id="heatmap-line"]')).toBeVisible();
  await expect(page.locator('#feature_grid [data-feature-id="footprint"]')).toHaveCount(0);
  await expect(page.locator('#feature_grid [data-feature-id="rectangle"]')).toHaveCount(0);
  await expect(page.locator('#feature_grid [data-feature-id="accessibility"]')).toHaveCount(0);
  await expect(page.locator('#feature_grid [data-feature-id="volume-profile"]')).toHaveCount(0);
  await expect(page.locator('#feature_grid [data-feature-id="anchored-text"]')).toHaveCount(0);
  await expect(page.locator('#feature_grid [data-feature-id="image-watermark"]')).toHaveCount(0);
  await expect(page.locator('#feature_grid [data-feature-id="partial-price-line"]')).toHaveCount(0);
  await expect(page.locator("#plugin_watermark_toggle")).toHaveCount(0);
  await expect(page.locator("#watermark_group")).toHaveCount(1);
  await expect(page.locator('#drawings_group [data-tool="rectangle"]')).toHaveCount(1);
  await expect(page.locator('#drawings_group [data-tool="long_position"]')).toHaveCount(1);
  await expect(page.locator('#drawings_group [data-tool="short_position"]')).toHaveCount(1);
  await expect(page.locator("#volume_profile_toggle")).toHaveCount(1);

  await page.locator('#series_grid [data-series-id="hlc-area"]').click();
  await expect(page.locator('#series_grid [data-series-id="hlc-area"]')).toHaveAttribute("aria-pressed", "true");
  expect(await page.evaluate(() => window.__demo_catalogs.series.active_id())).toBe("hlc-area");
  expect(await page.evaluate(() => window.__chart.series_order().filter((item) => item.series_type() === "hlc_area").length)).toBe(1);
  expect(await page.evaluate(() => window.__main.options().visible)).toBe(false);

  await page.click('#tool_rail [data-panel-target="lab"]');
  await page.locator('[data-feature-id="tooltip"]').click();
  expect(await page.evaluate(() => window.__demo_catalogs.lab.active_ids())).toEqual(["tooltip"]);
  expect(await page.evaluate(() => window.__demo_catalogs.series.active_id())).toBe("hlc-area");
  await page.locator("#feature_clear").click();
  expect(await page.evaluate(() => window.__demo_catalogs.lab.active_ids())).toEqual([]);
  expect(await page.evaluate(() => window.__demo_catalogs.series.active_id())).toBe("hlc-area");
  await page.evaluate(() => window.__demo_catalogs.series.clear());
  expect(await page.evaluate(() => window.__chart.series_order().filter((item) => item.series_type() === "hlc_area").length)).toBe(0);
  expect(await page.evaluate(() => window.__main.options().visible)).toBe(true);
});

test("Series launches a readable tick-driven footprint preview", async ({ page }) => {
  await open_demo(page);
  const anchor = await page.evaluate(() => {
    const range = window.__chart.time_scale().get_visible_logical_range();
    const logical = Math.floor(range.to) - 4;
    const price = window.__main.data_by_index(logical).close;
    const drawing = window.__chart.add_drawing("horizontal_line", [{ logical, price }]);
    window.__footprint_sma = window.__chart.add_sma(window.__main, 20);
    return {
      drawing_id: drawing.id,
      logical,
      price,
      bar_spacing: window.__chart.time_scale().options().bar_spacing,
      margins: window.__main.price_scale().options().scale_margins,
    };
  });
  await page.click('#tool_rail [data-panel-target="series"]');
  await page.locator('#series_grid [data-series-id="footprint"]').click();
  await expect(page.locator("#candle_style")).toBeHidden();
  const state = await page.evaluate((anchor) => {
    const footprint = window.__chart.series_order().find((series) => series.series_type() === "footprint");
    const bars = footprint?.footprint_bars() ?? [];
    const drawing = window.__chart.drawings().find((item) => item.id === anchor.drawing_id);
    return {
      active: window.__demo_catalogs.series.active_id(),
      visible: footprint?.options().visible,
      price_line_visible: footprint?.options().price_line_visible,
      last_value_visible: footprint?.options().last_value_visible,
      countdown_visible: footprint?.options().countdown_visible,
      bars: bars.length,
      levels: bars.map((bar) => bar.levels.length),
      has_stacked: bars.some((bar) => bar.levels.some(
        (level) => level.stacked_ask_imbalance || level.stacked_bid_imbalance,
      )),
      spacing: window.__chart.time_scale().options().bar_spacing,
      main_visible: window.__main.options().visible,
      footprint_scale_id: footprint?.price_scale_id(),
      main_scale_id: window.__main.price_scale_id(),
      sma_scale_id: window.__footprint_sma.price_scale_id(),
      drawing_scale_id: drawing?.options().price_scale_id,
      drawing_points: drawing?.points(),
      main_y: window.__main.price_to_coordinate(anchor.price),
      sma_y: window.__footprint_sma.price_to_coordinate(anchor.price),
      footprint_y: footprint?.price_to_coordinate(anchor.price),
      scale_ids: window.__chart.price_scales().map((scale) => scale.id),
    };
  }, anchor);
  expect(state).toMatchObject({
    active: "footprint",
    visible: true,
    price_line_visible: true,
    last_value_visible: true,
    countdown_visible: true,
    bars: 30,
    has_stacked: true,
    spacing: 104,
    main_visible: false,
    footprint_scale_id: "right",
    main_scale_id: "right",
    sma_scale_id: "right",
  });
  expect(state.scale_ids).not.toContain("footprint-dedicated");
  expect(state.drawing_scale_id).toBe("right");
  expect(state.drawing_points).toEqual([{ logical: anchor.logical, price: anchor.price }]);
  expect(state.footprint_y).toBeCloseTo(state.main_y, 10);
  expect(state.footprint_y).toBeCloseTo(state.sma_y, 10);

  // A dense tape: every bar spans many rows, so the preview reads like production order flow.
  expect(Math.min(...state.levels)).toBeGreaterThanOrEqual(5);
  expect(state.levels.reduce((sum, count) => sum + count, 0) / state.levels.length).toBeGreaterThan(14);

  await expect(page.locator("#footprint_style")).toBeVisible();
  const footprint_style = () => page.evaluate(() => {
    const options = window.__chart.series_order().find((series) => series.series_type() === "footprint").options();
    return { cell_mode: options.cell_mode, show_bar_summary: options.show_bar_summary, ask: options.ask_color };
  });
  expect(await footprint_style()).toEqual({ cell_mode: "bid_ask", show_bar_summary: true, ask: "#55b891" });
  await page.locator("#footprint_cell_mode").selectOption("volume_ladder");
  await page.locator("#footprint_stats").uncheck();
  expect(await footprint_style()).toEqual({ cell_mode: "volume_ladder", show_bar_summary: false, ask: "#55b891" });

  // Every style control reaches the engine through the public footprint options.
  const style_options = () => page.evaluate(() => {
    const options = window.__chart.series_order().find((series) => series.series_type() === "footprint").options();
    const keys = ["show_poc", "show_imbalances", "show_range_strip", "histogram_opacity", "text_weight",
      "strong_text_weight", "font_family", "poc_width", "range_up_color", "summary_text_color"];
    return Object.fromEntries(keys.map((key) => [key, options[key]]));
  });
  await page.locator("#footprint_show_poc").uncheck();
  await page.locator("#footprint_show_imbalances").uncheck();
  await page.locator("#footprint_show_range_strip").uncheck();
  await page.locator("#footprint_text_weight").selectOption("400");
  await page.locator("#footprint_strong_text_weight").selectOption("800");
  await page.locator("#footprint_font_family").selectOption({ label: "Monospace" });
  await page.locator("#footprint_poc_width").selectOption("3");
  await page.evaluate(() => {
    for (const [id, value] of [["footprint_histogram_opacity", "0.4"], ["footprint_range_up_color", "#00aa00"], ["footprint_summary_text_color", "#123456"]]) {
      const input = document.getElementById(id);
      input.value = value;
      input.dispatchEvent(new Event("input"));
    }
  });
  expect(await style_options()).toEqual({
    show_poc: false,
    show_imbalances: false,
    show_range_strip: false,
    histogram_opacity: 0.4,
    text_weight: 400,
    strong_text_weight: 800,
    font_family: "\"Geist Mono\", monospace",
    poc_width: 3,
    range_up_color: "#00aa00",
    summary_text_color: "#123456",
  });
  await page.locator("#footprint_colors_reset").click();
  expect(await style_options()).toMatchObject({ range_up_color: null, summary_text_color: null });

  await page.locator('#series_grid [data-series-id="footprint"]').click();
  await expect(page.locator("#footprint_style")).toBeHidden();
  const restored = await page.evaluate((drawing_id) => {
    const drawing = window.__chart.drawings().find((item) => item.id === drawing_id);
    return {
      active: window.__demo_catalogs.series.active_id(),
      main_visible: window.__main.options().visible,
      footprint_count: window.__chart.series_order().filter((series) => series.series_type() === "footprint").length,
      drawing_points: drawing?.points(),
      sma_scale_id: window.__footprint_sma.price_scale_id(),
      spacing: window.__chart.time_scale().options().bar_spacing,
      margins: window.__main.price_scale().options().scale_margins,
    };
  }, anchor.drawing_id);
  expect(restored).toEqual({
    active: null,
    main_visible: true,
    footprint_count: 0,
    drawing_points: [{ logical: anchor.logical, price: anchor.price }],
    sma_scale_id: "right",
    spacing: anchor.bar_spacing,
    margins: anchor.margins,
  });
});

test("a URL-opened footprint shows its own style controls", async ({ page }) => {
  await open_demo(page, "/?backend=canvas2d&forceFallbackAdapter=1&feature=footprint");
  expect(await page.evaluate(() => window.__demo_catalogs.series.active_id())).toBe("footprint");
  await page.click('#tool_rail [data-panel-target="series"]');
  await expect(page.locator("#footprint_style")).toBeVisible();
  await expect(page.locator("#candle_style")).toBeHidden();
});

test("every feature-lab card activates through its real public API wiring", async ({ page }) => {
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await open_demo(page);
  const features = await page.locator("#feature_grid .feature-card").evaluateAll((cards) =>
    cards.map((card) => ({ id: card.dataset.featureId, kind: card.dataset.featureKind, disabled: card.disabled })),
  );
  for (const feature of features) {
    if (feature.disabled) continue;
    await page.evaluate((id) => window.__demo_catalogs.lab.activate(id), feature.id);
    expect(await page.evaluate((id) => window.__demo_catalogs.lab.active_ids().includes(id), feature.id)).toBe(true);
    if (feature.kind !== "trading") await page.evaluate((id) => window.__demo_catalogs.lab.activate(id), feature.id);
  }
  await page.evaluate(() => window.__demo_catalogs.lab.clear());
  expect(await page.evaluate(() => window.__demo_catalogs.lab.active_ids())).toEqual([]);
  expect(errors).toEqual([]);
});

test("order-flow cards add and remove depth layers and sub-panes", async ({ page }) => {
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await open_demo(page);
  const panes = () => page.evaluate(() => window.__chart.panes().length);
  const base_panes = await panes();
  await page.click('#tool_rail [data-panel-target="lab"]');
  await page.locator('[data-feature-filter="orderflow"]').click();
  await expect(page.locator("#feature_grid .feature-card:not([hidden])")).toHaveCount(5);
  for (const id of ["depth-heatmap", "depth-profile", "delta-histogram", "cvd"]) {
    await page.locator(`[data-feature-id="${id}"]`).click();
    await expect(page.locator(`[data-feature-id="${id}"]`)).toHaveAttribute("aria-pressed", "true");
  }
  expect(await panes()).toBe(base_panes + 2);
  expect(await page.evaluate(() => window.__chart.depth_stream_id("DEMO:BOOK"))).not.toBeNull();
  await page.locator("#feature_clear").click();
  expect(await panes()).toBe(base_panes);
  expect(await page.evaluate(() => window.__chart.depth_stream_id("DEMO:BOOK"))).toBeNull();
  await page.locator('[data-feature-id="depth-heatmap"]').click();
  expect(await page.evaluate(() => window.__demo_catalogs.lab.active_ids())).toEqual(["depth-heatmap"]);
  expect(errors).toEqual([]);
});

test("options volume card draws calls above and puts below zero in one sub-pane", async ({ page }) => {
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await open_demo(page);
  const base_panes = await page.evaluate(() => window.__chart.panes().length);
  await page.click('#tool_rail [data-panel-target="lab"]');
  await page.locator('[data-feature-filter="orderflow"]').click();
  await page.locator('[data-feature-id="options-volume"]').click();
  await expect(page.locator('[data-feature-id="options-volume"]')).toHaveAttribute("aria-pressed", "true");
  const shown = await page.evaluate(() => {
    const panes = window.__chart.panes();
    const series = panes.at(-1).get_series();
    const price_times = window.__demo_catalogs.series.interaction_series().data().map((row) => row.time);
    return {
      panes: panes.length,
      kinds: series.map((s) => s.series_type()),
      titles: series.map((s) => s.options().title),
      calls_up: series[0].data().every((row) => row.value >= 0),
      puts_down: series[1].data().every((row) => row.value <= 0),
      same_times: [0, 1].every((i) => JSON.stringify(series[i].data().map((row) => row.time)) === JSON.stringify(price_times)),
      axis_label: series[0].price_formatter()(4000),
      share: panes.at(-1).get_stretch_factor() / panes[0].get_stretch_factor(),
      colors: series.map((s) => s.options().color),
      market: [window.__chart.options().layout.bullishColor, window.__chart.options().layout.bearishColor],
    };
  });
  expect(shown.colors, "calls and puts paint the theme's positive and negative colors").toEqual(shown.market);
  delete shown.colors;
  delete shown.market;
  expect(shown).toEqual({
    panes: base_panes + 1,
    kinds: ["histogram", "histogram"],
    titles: ["Calls", "Puts"],
    calls_up: true,
    puts_down: true,
    same_times: true,
    axis_label: expect.stringMatching(/^4(\.0)?K$/),
    share: expect.closeTo(0.15, 9),
  });
  await page.locator('[data-feature-id="options-volume"]').click();
  expect(await page.evaluate(() => window.__chart.panes().length)).toBe(base_panes);
  expect(errors).toEqual([]);
});

test("Delta Tooltip is unavailable on candlesticks and becomes available on area series", async ({ page }) => {
  await open_demo(page);
  const delta = page.locator('[data-feature-id="delta-tooltip"]');

  await expect(delta).toBeDisabled();
  await page.evaluate(() => window.__demo_catalogs.lab.activate("delta-tooltip"));
  expect(await page.evaluate(() => window.__demo_catalogs.lab.active_ids())).not.toContain("delta-tooltip");

  await page.click('#tool_rail [data-panel-target="series"]');
  await page.locator('input[name="series"][value="area"]').check();
  await expect(delta).toBeEnabled();
  await page.evaluate(() => window.__demo_catalogs.lab.activate("delta-tooltip"));
  expect(await page.evaluate(() => window.__demo_catalogs.lab.active_ids())).toContain("delta-tooltip");

  await page.locator('input[name="series"][value="candlestick"]').check();
  await expect(delta).toBeDisabled();
  await expect.poll(() => page.evaluate(() => window.__demo_catalogs.lab.active_ids())).not.toContain("delta-tooltip");
});

test("hollow candles are a Series choice backed by the canonical candlestick series", async ({ page }) => {
  await open_demo(page);
  await page.click('#tool_rail [data-panel-target="series"]');
  await page.locator('input[name="series"][value="hollow_candlestick"]').check();
  expect(await page.evaluate(() => ({
    kind: window.__main.series_type(),
    up: window.__main.options().up_color,
    down: window.__main.options().down_color,
  }))).toEqual({ kind: "candlestick", up: "transparent", down: "transparent" });

  await page.locator('input[name="series"][value="candlestick"]').check();
  expect(await page.evaluate(() => ({
    kind: window.__main.series_type(),
    up: window.__main.options().up_color,
    down: window.__main.options().down_color,
  }))).toEqual({ kind: "candlestick", up: "#55b891", down: "#b95d6f" });

  await page.locator('input[name="series"][value="histogram"]').check();
  expect(await page.evaluate(() => window.__main.series_type())).toBe("histogram");
});

test("reported plugin scenarios use full data and official line compositions", async ({ page }) => {
  await open_demo(page);
  const inspect = () => page.evaluate(() => window.__chart.series_order().map((series) => ({
    type: series.series_type(),
    points: series.data().length,
    first_cells: series.series_type() === "heatmap" ? series.data()[0]?.cells.length : null,
  })));

  const initial_lines = (await inspect()).filter((item) => item.type === "line").length;
  await page.evaluate(() => window.__demo_catalogs.series.activate("heatmap-standalone"));
  let series = await inspect();
  expect(series.find((item) => item.type === "heatmap")).toMatchObject({
    points: await page.evaluate(() => window.__data.length),
    first_cells: 10,
  });
  expect(series.filter((item) => item.type === "line")).toHaveLength(initial_lines);
  expect(await page.evaluate(() => window.__chart.time_scale().options())).toMatchObject({
    min_bar_spacing: 4,
    bar_spacing: 21,
  });

  await page.evaluate(() => window.__demo_catalogs.series.activate("heatmap-line"));
  series = await inspect();
  expect(series.find((item) => item.type === "heatmap")).toMatchObject({
    points: await page.evaluate(() => window.__data.length),
    first_cells: 13,
  });
  expect(series.filter((item) => item.type === "line")).toHaveLength(initial_lines + 1);
  expect(await page.evaluate(async () => {
    const { default_theme_name, theme_palette } = await import("/dist/aeris_charts_financial.js");
    return window.__chart.series_order().at(-1).options().color === theme_palette(default_theme_name).accent;
  })).toBe(true);

  await page.evaluate(() => window.__demo_catalogs.series.activate("shaded-background"));
  series = await inspect();
  expect(series.find((item) => item.type === "background_shade")?.points).toBe(await page.evaluate(() => window.__data.length));
  expect(series.filter((item) => item.type === "line")).toHaveLength(initial_lines + 1);
  const shade_state = await page.evaluate(() => {
    const shade = window.__chart.series_order().find((item) => item.series_type() === "background_shade");
    const line = window.__chart.series_order().at(-1);
    const values = shade.data().map((point) => point.value);
    return {
      shade_options: shade.options(),
      line_options: line.options(),
      same_data: JSON.stringify(shade.data()) === JSON.stringify(line.data()),
      value_range: [Math.min(...values), Math.max(...values)],
    };
  });
  const primary = await page.evaluate(async () => {
    const { default_theme_name, theme_palette } = await import("/dist/aeris_charts_financial.js");
    return theme_palette(default_theme_name).accent;
  });
  expect(shade_state).toMatchObject({
    shade_options: { low_value: 0, high_value: 1000 },
    line_options: { color: primary, line_width: 2, price_line_visible: true },
    same_data: true,
  });
  expect(shade_state.value_range[0]).toBeGreaterThan(150);
  expect(shade_state.value_range[1]).toBeLessThan(900);
});

test("brushable area compares chronological delta in either primary-drag direction", async ({ page }) => {
  await open_demo(page);
  await page.click('#tool_rail [data-panel-target="series"]');
  await page.locator('#series_grid [data-series-id="brushable-area"]').click();
  const targets = await page.evaluate(() => {
    const feature = window.__demo_catalogs.series.interaction_series();
    if (feature.series_type() !== "area") throw new Error("brushable demo must use an ordinary Area series");
    const data = feature.data();
    const pane = window.__chart.panes()[0].get_geometry();
    const visible = window.__chart.time_scale().get_visible_logical_range();
    const pair = (descending) => {
      for (let gap = 20; gap < Math.min(160, data.length); gap += 10) {
        for (let index = Math.max(gap, Math.ceil(visible.from) + gap);
          index <= Math.min(data.length - 1, Math.floor(visible.to)); index += 1) {
          const first_index = index - gap;
          const first = data[first_index];
          const second = data[index];
          const x1 = window.__chart.time_scale().logical_to_coordinate(first_index);
          const x2 = window.__chart.time_scale().logical_to_coordinate(index);
          if (x1 !== null && x2 !== null && Math.abs(x2 - x1) >= 24
            && x1 >= 0 && x1 <= pane.width && x2 >= 0 && x2 <= pane.width
            && ((second.value < first.value) === descending)) {
            return [first_index, index];
          }
        }
      }
      throw new Error(`No ${descending ? "descending" : "ascending"} pair in brush data`);
    };
    const canvases = window.__chart.chart_element().querySelectorAll("canvas");
    const bounds = canvases[canvases.length - 1].getBoundingClientRect();
    const point = (index) => ({
      x: bounds.left + pane.left + window.__chart.time_scale().logical_to_coordinate(index),
      y: bounds.top + pane.top + pane.height * 0.5,
    });
    const [down_from, down_to] = pair(true);
    const [up_from, up_to] = pair(false);
    return {
      down_from: point(down_from),
      down_to: point(down_to),
      up_from: point(up_from),
      up_to: point(up_to),
    };
  });
  const drag = async (from, to, positive) => {
    await page.mouse.move(from.x, from.y);
    await page.mouse.down();
    await page.mouse.move(to.x, to.y, { steps: 4 });
    await expect.poll(() => page.evaluate(() => {
      return window.__demo_catalogs.series.interaction_range()?.positive ?? null;
    })).toBe(positive);
    await page.mouse.up();
    await page.mouse.move((from.x + to.x) * 0.5, from.y + 12);
    return page.evaluate(() => {
      const brush = window.__demo_catalogs.series.interaction_range();
      return {
        positive: brush?.positive ?? null,
        range: brush === null ? null : { from: brush.from, to: brush.to },
        active: window.__demo_catalogs.series.active_id(),
        kind: window.__demo_catalogs.series.interaction_series().series_type(),
      };
    });
  };

  const expect_brush = (result, positive) => {
    expect(result).toMatchObject({ positive, active: "brushable-area", kind: "area" });
    expect(result.range.to).toBeGreaterThan(result.range.from);
  };
  expect_brush(await drag(targets.down_from, targets.down_to, false), false);
  expect_brush(await drag(targets.down_to, targets.down_from, false), false);
  expect_brush(await drag(targets.up_to, targets.up_from, true), true);
});

test("theme action and compact inspector remain directly usable", async ({ page }) => {
  await page.setViewportSize({ width: 760, height: 820 });
  await open_demo(page);
  const initial = await page.locator("html").getAttribute("data-theme");
  await page.locator("#theme_toggle").click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", initial === "light" ? "dark" : "light");
  await expect(page.locator("#theme_select")).toHaveValue(initial === "light" ? "dark" : "light");

  await expect(page.locator("#inspector")).not.toHaveAttribute("data-open", "true");
  await page.locator("#inspector_toggle").click();
  await expect(page.locator("#inspector")).toHaveAttribute("data-open", "true");
  expect(await page.evaluate(() => document.documentElement.scrollWidth > document.documentElement.clientWidth)).toBe(false);
});

for (const [backend, url] of [
  ["webgpu", "/"],
  ["canvas2d", "/?backend=canvas2d&forceFallbackAdapter=1"],
]) {
  test(`${backend} live-price pulse stops when a line becomes candles without a reload`, async ({ page }) => {
    await open_demo(page, url);
    const pulse = () => page.evaluate(() => ({
      option: window.__main.options().last_price_animation,
      animating: window.__chart.wasm.wants_animation(),
    }));
    // The demo re-sends the line's default-on pulse with its style; that must not become an
    // opt-in that survives the switch to candles or bars.
    await page.click('#tool_rail [data-panel-target="series"]');
    await page.locator('input[name="series"][value="line"]').check();
    expect(await pulse()).toEqual({ option: true, animating: true });
    for (const kind of ["candlestick", "hollow_candlestick", "bar"]) {
      await page.locator(`input[name="series"][value="${kind}"]`).check();
      expect(await pulse(), kind).toEqual({ option: false, animating: false });
      await page.locator('input[name="series"][value="area"]').check();
      expect(await pulse(), `area after ${kind}`).toEqual({ option: true, animating: true });
    }
    // A user's explicit opt-out still survives type changes.
    await page.locator("#last_price_pulse_toggle").uncheck();
    await page.locator('input[name="series"][value="candlestick"]').check();
    await page.locator('input[name="series"][value="line"]').check();
    expect(await pulse()).toEqual({ option: false, animating: false });
  });
}
