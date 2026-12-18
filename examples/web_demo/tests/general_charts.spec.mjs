import { test, expect } from "@playwright/test";
import { PNG } from "pngjs";
import { readFileSync } from "node:fs";

const general_catalog = JSON.parse(readFileSync(new URL("../general_catalog.json", import.meta.url), "utf8"));

test("layout families render and return typed exact hits through the public chart API", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const results = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const samples = [
      ["funnel", { type: "funnel", stages: [{ id: "a", label: "A", value: 3 }, { id: "b", label: "B", value: 2 }], }, "stage"],
      ["treemap", { type: "hierarchy", nodes: [{ id: "root", parent: null, label: "Root", value: null }, { id: "leaf", parent: "root", label: "Leaf", value: 3 }] }, "node"],
      ["sankey", { type: "flow", nodes: [{ id: "a", label: "A" }, { id: "b", label: "B" }], links: [{ source: "a", target: "b", value: 3 }] }, "node"],
      ["sunburst", { type: "hierarchy", nodes: [{ id: "root", parent: null, label: "Root", value: null }, { id: "leaf", parent: "root", label: "Leaf", value: 3 }] }, "node"],
    ];
    const out = [];
    for (const [kind, data, element] of samples) {
      const host = document.createElement("div");
      Object.assign(host.style, { width: "400px", height: "300px" });
      document.body.appendChild(host);
      const chart = await create_chart(host, { backend: "canvas2d", autoSize: false, initialPane: { horizontal_domain: { type: "layout" } } });
      try {
        const series = chart.add_layout_series(kind, { pane: 0, title: kind }, data);
        let hit = null;
        for (let y = 10; y < 290 && hit === null; y += 10) {
          for (let x = 10; x < 390 && hit === null; x += 10) {
            const candidate = chart.layout_hit_test(0, x, y);
            if (candidate?.element === element) hit = candidate;
          }
        }
        const populated = hit !== null && hit.series === series.id && hit.title === kind && hit.value === 3;
        series.set_data(data);
        series.remove();
        out.push({ kind, populated, cleared: chart.layout_hit_test(0, 200, 150) === null });
      } finally {
        chart.remove();
        host.remove();
      }
    }
    return out;
  });
  expect(results).toEqual([
    { kind: "funnel", populated: true, cleared: true },
    { kind: "treemap", populated: true, cleared: true },
    { kind: "sankey", populated: true, cleared: true },
    { kind: "sunburst", populated: true, cleared: true },
  ]);
});

test("layout families survive public V2 export and restore", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const makeHost = () => {
      const host = document.createElement("div");
      Object.assign(host.style, { width: "400px", height: "300px" });
      document.body.appendChild(host);
      return host;
    };
    const firstHost = makeHost();
    const first = await create_chart(firstHost, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "layout" } },
    });
    const samples = [
      ["funnel", { type: "funnel", stages: [{ id: "a", label: "A", value: 3 }, { id: "b", label: "B", value: 2 }] }],
      ["treemap", { type: "hierarchy", nodes: [{ id: "root", parent: null, label: "Root", value: null }, { id: "leaf", parent: "root", label: "Leaf", value: 3 }] }],
      ["sankey", { type: "flow", nodes: [{ id: "a", label: "A" }, { id: "b", label: "B" }], links: [{ source: "a", target: "b", value: 3 }] }],
      ["sunburst", { type: "hierarchy", nodes: [{ id: "root", parent: null, label: "Root", value: null }, { id: "leaf", parent: "root", label: "Leaf", value: 3 }] }],
    ];
    let snapshot;
    let originalHits;
    const hits = (chart) => {
      const result = [];
      for (let y = 10; y < 290; y += 10) {
        for (let x = 10; x < 390; x += 10) {
          result.push(chart.layout_hit_test(0, x, y));
        }
      }
      return result;
    };
    try {
      for (const [kind, data] of samples) first.add_layout_series(kind, { pane: 0, title: kind }, data);
      snapshot = first.export_state();
      originalHits = hits(first);
    } finally {
      first.remove();
      firstHost.remove();
    }
    const secondHost = makeHost();
    const second = await create_chart(secondHost, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "layout" } },
    });
    try {
      second.import_state(snapshot);
      const restored = second.export_state();

      const handles = second.layout_series();
      const result = {
        equal: JSON.stringify(restored) === JSON.stringify(snapshot),
        datasetCount: restored.layout_datasets?.length,
        seriesCount: restored.layout_series?.length,
        hitsEqual: JSON.stringify(hits(second)) === JSON.stringify(originalHits),
        catalogKinds: handles.map((handle) => handle.kind),
        accessibleStage: handles[0].accessibility_snapshot(0, 1).items[0],
      };
      handles[0].apply_options({ title: "Updated", color: "#008800", data_labels: true });
      result.updatedOptions = handles[0].options();
      try { handles[0].apply_options({ color: "bad-color" }); } catch (error) { result.invalidStyle = error.code; }
      result.styleUnchanged = JSON.stringify(handles[0].options()) === JSON.stringify(result.updatedOptions);
      handles[0].set_data({ type: "funnel", stages: [{ id: "updated", label: "Updated", value: 7 }] });
      result.updatedValue = second.export_state().layout_datasets[0].input.Funnel[0].value;
      handles[0].remove();
      result.afterRemoval = second.layout_series().length;
      return result;
    } finally {
      second.remove();
      secondHost.remove();
    }
  });
  expect(result).toEqual({
    equal: true, datasetCount: 4, seriesCount: 4, hitsEqual: true,
    catalogKinds: ["funnel", "treemap", "sankey", "sunburst"], updatedValue: 7, afterRemoval: 3,
    accessibleStage: { element: "stage", row: 0, id: "a", label: "A", value: 3, selected: false },
    updatedOptions: { pane: 0, title: "Updated", color: "#008800", data_labels: true, visible: true },
    invalidStyle: "invalid_options", styleUnchanged: true,
  });
});
test("restored layout series sharing a dataset remove independently", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "400px", height: "300px" });
    document.body.appendChild(host);
    const create = () => create_chart(host, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "layout" } },
    });
    let chart = await create();
    const data = { type: "hierarchy", nodes: [
      { id: "root", parent: null, label: "Root", value: null },
      { id: "leaf", parent: "root", label: "Leaf", value: 3 },
    ] };
    chart.add_layout_series("treemap", { pane: 0 }, data);
    chart.add_layout_series("sunburst", { pane: 0 }, data);
    const state = chart.export_state();
    chart.remove();
    state.layout_series[1].dataset = state.layout_series[0].dataset;
    state.layout_datasets.pop();
    chart = await create();
    try {
      chart.import_state(state);
      const [map, burst] = chart.layout_series();
      let notifications = 0;
      burst.subscribe_data_changed(() => { notifications += 1; });
      map.set_data({ type: "hierarchy", nodes: [
        { id: "root", parent: null, label: "Root", value: null },
        { id: "leaf", parent: "root", label: "Leaf", value: 9 },
      ] });
      const sharedValue = burst.accessibility_snapshot(0, 2).items[1].value;
      map.remove();
      const afterFirst = chart.layout_series().length;
      const datasetAfterFirst = chart.export_state().layout_datasets.length;
      burst.remove();
      return {
        afterFirst, datasetAfterFirst, sharedValue, notifications,
        afterSecond: chart.layout_series().length,
        datasetAfterSecond: chart.export_state().layout_datasets?.length ?? 0,
      };
    } finally {
      chart.remove();
      host.remove();
    }
  });
  expect(result).toEqual({ afterFirst: 1, datasetAfterFirst: 1, sharedValue: 9, notifications: 1,
    afterSecond: 0, datasetAfterSecond: 0 });
});
test("layout series participate in keyboard accessibility and refresh after restore", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const initial = await page.evaluate(async () => {
    const api = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "400px", height: "300px" });
    document.body.appendChild(host);
    const chart = await api.create_chart(host, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "layout" } },
    });
    const accessibility = api.enable_accessibility(chart);
    const series = chart.add_layout_series("funnel", { pane: 0, title: "Stages" }, {
      type: "funnel", stages: [{ id: "a", label: "Alpha", value: 10 }, { id: "b", label: "Beta", value: 4 }],
    });
    await Promise.resolve();
    window.__layout_a11y = { chart, host, series, accessibility };
    accessibility.focus(0);
    return { label: host.querySelector(".aeris_charts-a11y-layer")?.getAttribute("aria-label"),
      stableHandle: chart.layout_series()[0] === series };
  });
  expect(initial.stableHandle).toBe(true);
  expect(initial.label).toContain("Stages");
  const beforeFocus = await page.evaluate(() => window.__layout_a11y.chart.take_screenshot().toDataURL());
  await page.keyboard.press("ArrowRight");
  await expect.poll(() => page.evaluate(() =>
    window.__layout_a11y.host.querySelector(".aeris_charts-a11y-live-region")?.textContent)).toContain("Alpha");
  const afterFocus = await page.evaluate(() => window.__layout_a11y.chart.take_screenshot().toDataURL());
  const beforePixels = PNG.sync.read(Buffer.from(beforeFocus.split(",")[1], "base64"));
  const afterPixels = PNG.sync.read(Buffer.from(afterFocus.split(",")[1], "base64"));
  let focusPixels = 0;
  for (let index = 0; index < beforePixels.data.length; index += 4) {
    if (beforePixels.data[index] !== afterPixels.data[index]
      || beforePixels.data[index + 1] !== afterPixels.data[index + 1]
      || beforePixels.data[index + 2] !== afterPixels.data[index + 2]) focusPixels += 1;
  }
  expect(focusPixels).toBeGreaterThan(10);
  await page.keyboard.press("Enter");
  expect(await page.evaluate(() => window.__layout_a11y.chart.layout_selected_hit()?.id)).toBe("a");
  await page.keyboard.press("Escape");
  expect(await page.evaluate(() => window.__layout_a11y.chart.layout_selected_hit())).toBeNull();
  const updatedLabel = await page.evaluate(() => {
    const { host, series } = window.__layout_a11y;
    series.apply_options({ title: "Updated stages" });
    return host.querySelector(".aeris_charts-a11y-layer")?.getAttribute("aria-label");
  });
  expect(updatedLabel).toContain("Updated stages");
  const restored = await page.evaluate(async () => {
    const { chart, series, host, accessibility } = window.__layout_a11y;
    const state = chart.export_state();
    accessibility.detach(); chart.remove(); host.remove();
    let stale = false;
    try { series.options(); } catch (error) { stale = error.code === "invalid_handle"; }
    const api = await import("/dist/aeris_charts_financial.js");
    const nextHost = document.createElement("div");
    Object.assign(nextHost.style, { width: "400px", height: "300px" });
    document.body.appendChild(nextHost);
    const nextChart = await api.create_chart(nextHost, { backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "layout" } } });
    const nextAccessibility = api.enable_accessibility(nextChart);
    nextChart.import_state(state);
    const label = nextHost.querySelector(".aeris_charts-a11y-layer")?.getAttribute("aria-label");
    const stableRestoredHandle = nextChart.layout_series()[0] === nextChart.layout_series()[0];
    nextAccessibility.detach(); nextChart.remove(); nextHost.remove();
    delete window.__layout_a11y;
    return { stale, label, stableRestoredHandle };
  });
  expect(restored).toEqual({ stale: true, label: expect.stringContaining("Updated stages"), stableRestoredHandle: true });
});
test("Sankey exposes a focusable chart and bounded node/link descriptions", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const initial = await page.evaluate(async () => {
    const api = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "400px", height: "300px" });
    host.id = "sankey-a11y-host";
    document.body.appendChild(host);
    const chart = await api.create_chart(host, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "layout" } },
    });
    const series = chart.add_layout_series("sankey", { pane: 0, title: "Flow comparison" }, {
      type: "flow",
      nodes: [{ id: "a", label: "Source" }, { id: "b", label: "Destination" }],
      links: [{ source: "a", target: "b", value: 3 }],
    });
    const accessibility = api.enable_accessibility(chart, { chart_title: "Flow comparison" });
    accessibility.focus(0);
    window.__sankey_a11y = { chart, host, series, accessibility };
    const layer = host.querySelector(".aeris_charts-a11y-layer");
    return {
      role: layer?.getAttribute("role"),
      tab_index: layer?.getAttribute("tabindex"),
      label: layer?.getAttribute("aria-label"),
      snapshot: series.accessibility_snapshot(0, 10),
    };
  });
  expect(initial.role).toBe("application");
  expect(initial.tab_index).toBe("0");
  expect(initial.label).toContain("Flow comparison");
  expect(initial.snapshot.total).toBe(3);
  expect(initial.snapshot.items).toMatchObject([
    { element: "node", id: "a", label: "Source", value: 3 },
    { element: "node", id: "b", label: "Destination", value: 3 },
    { element: "link", id: "a→b", label: "a to b", value: 3 },
  ]);
  await page.keyboard.press("ArrowRight");
  await expect(page.locator("#sankey-a11y-host .aeris_charts-a11y-live-region")).toContainText("Source");
  await page.keyboard.press("ArrowRight");
  await expect(page.locator("#sankey-a11y-host .aeris_charts-a11y-live-region")).toContainText("Destination");
  await page.keyboard.press("ArrowRight");
  await expect(page.locator("#sankey-a11y-host .aeris_charts-a11y-live-region")).toContainText("a to b");
  await page.evaluate(() => {
    const { chart, host, accessibility } = window.__sankey_a11y;
    accessibility.detach(); chart.remove(); host.remove(); delete window.__sankey_a11y;
  });
});
test("layout legend toggles visibility and persists it through V2 restore", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const id = await page.evaluate(async () => {
    const api = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "400px", height: "300px" });
    document.body.appendChild(host);
    const chart = await api.create_chart(host, { backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "layout" } } });
    const legendHost = document.createElement("div");
    document.body.appendChild(legendHost);
    const legend = api.create_general_legend(chart, legendHost, { pane: 0 });
    const series = chart.add_layout_series("funnel", { pane: 0, title: "Stages" }, {
      type: "funnel", stages: [{ id: "a", label: "Alpha", value: 5 }],
    });
    window.__layout_legend = { api, chart, host, legendHost, legend, series };
    return series.id;
  });
  const button = page.locator(`[data-series="layout:${id}"]`);
  await expect(button).toHaveAttribute("aria-label", "Hide Stages");
  await button.click();
  const hidden = await page.evaluate(() => {
    const { chart, series } = window.__layout_legend;
    return { option: series.options().visible, persisted: chart.export_state().layout_series[0].visible,
      hit: chart.layout_hit_test(0, 200, 150) };
  });
  expect(hidden).toEqual({ option: false, persisted: false, hit: null });
  const restored = await page.evaluate(async () => {
    const { api, chart, host, legendHost, legend } = window.__layout_legend;
    const state = chart.export_state();
    legend.detach(); chart.remove(); host.remove(); legendHost.remove();
    const nextHost = document.createElement("div");
    Object.assign(nextHost.style, { width: "400px", height: "300px" });
    document.body.appendChild(nextHost);
    const nextChart = await api.create_chart(nextHost, { backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "layout" } } });
    const nextLegendHost = document.createElement("div");
    document.body.appendChild(nextLegendHost);
    const nextLegend = api.create_general_legend(nextChart, nextLegendHost, { pane: 0 });
    nextChart.import_state(state);
    window.__layout_legend = { chart: nextChart, host: nextHost, legendHost: nextLegendHost, legend: nextLegend };
    return nextChart.layout_series()[0].options().visible;
  });
  expect(restored).toBe(false);
  const restoredButton = page.locator(`[data-series="layout:${id}"]`);
  await expect(restoredButton).toHaveAttribute("aria-label", "Show Stages");
  await restoredButton.click();
  expect(await page.evaluate(() => window.__layout_legend.chart.layout_series()[0].options().visible)).toBe(true);
  await page.evaluate(() => {
    const { chart, host, legendHost, legend } = window.__layout_legend;
    legend.detach(); chart.remove(); host.remove(); legendHost.remove(); delete window.__layout_legend;
  });
});
test("layout funnel routes pointer hover, click selection, Escape and replacement through the public host", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const point = await page.evaluate(async () => {
    const api = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "400px", height: "300px", position: "fixed", left: "0px", top: "0px", zIndex: "9999" });
    document.body.appendChild(host);
    const chart = await api.create_chart(host, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "layout" } },
    });
    const series = chart.add_layout_series("funnel", { pane: 0, title: "Stages" }, {
      type: "funnel", stages: [{ id: "top", label: "Top", value: 10 }, { id: "bottom", label: "Bottom", value: 4 }],
    });
    const tooltip = api.create_general_tooltip(chart, host, { pane: 0 });
    let location = null;
    for (let y = 10; y < 290 && location === null; y += 10) {
      for (let x = 10; x < 390 && location === null; x += 10) {
        if (chart.layout_hit_test(0, x, y)?.id === "top") location = { x, y };
      }
    }
    window.__layout_input = { chart, series, host, tooltip, hovers: [] };
    chart.subscribe_crosshair_move((event) => window.__layout_input.hovers.push(event.layout_hit));
    const bounds = host.getBoundingClientRect();
    const geometry = chart.panes()[0].get_geometry();
    return location && { x: bounds.left + geometry.left + location.x, y: bounds.top + location.y };
  });
  expect(point).not.toBeNull();
  await page.mouse.move(point.x, point.y);
  await expect.poll(() => page.evaluate(() => window.__layout_input.hovers.at(-1)?.id)).toBe("top");
  await expect.poll(() => page.evaluate(() =>
    window.__layout_input.host.querySelector('[role="tooltip"]')?.textContent)).toContain("Stages: 10");
  await page.mouse.click(point.x, point.y);
  expect(await page.evaluate(() => window.__layout_input.chart.layout_selected_hit()?.id)).toBe("top");
  await page.evaluate(() => window.__layout_input.series.set_data({
    type: "funnel", stages: [{ id: "new", label: "New", value: 5 }],
  }));
  expect(await page.evaluate(() => window.__layout_input.chart.layout_selected_hit())).toBeNull();
  await page.waitForTimeout(550); // Keep the next click outside the engine's 500 ms double-click window.
  await page.mouse.click(point.x, point.y);
  expect(await page.evaluate(() => window.__layout_input.chart.layout_selected_hit()?.id)).toBe("new");
  await page.keyboard.press("Escape");
  expect(await page.evaluate(() => window.__layout_input.chart.layout_selected_hit())).toBeNull();
  await page.evaluate(() => {
    window.__layout_input.tooltip.detach();
    window.__layout_input.chart.remove();
    window.__layout_input.host.remove();
    delete window.__layout_input;
  });
});
test("opt-in layout labels reach Canvas2D pixels", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const captures = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const frames = [];
    for (const data_labels of [false, true]) {
      const host = document.createElement("div");
      Object.assign(host.style, { width: "400px", height: "300px" });
      document.body.appendChild(host);
      const chart = await create_chart(host, {
        backend: "canvas2d", autoSize: false,
        initialPane: { horizontal_domain: { type: "layout" } },
      });
      try {
        chart.add_layout_series("funnel", { pane: 0, data_labels }, {
          type: "funnel", stages: [{ id: "one", label: "Visible label", value: 5 }],
        });
        frames.push(chart.take_screenshot().toDataURL());
      } finally {
        chart.remove();
        host.remove();
      }
    }
    return frames;
  });
  const images = captures.map((data) => PNG.sync.read(Buffer.from(data.split(",")[1], "base64")));
  expect(images[0].width).toBe(images[1].width);
  expect(images[0].height).toBe(images[1].height);
  let differing = 0;
  for (let index = 0; index < images[0].data.length; index += 4) {
    if (images[0].data[index] !== images[1].data[index]
      || images[0].data[index + 1] !== images[1].data[index + 1]
      || images[0].data[index + 2] !== images[1].data[index + 2]) differing += 1;
  }
  expect(differing).toBeGreaterThan(20);
});
test("layout value updates use the shared browser animation clock and settle", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const started = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "400px", height: "300px" });
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "layout" } } });
    const series = chart.add_layout_series("funnel", { pane: 0 }, {
      type: "funnel", stages: [
        { id: "a", label: "A", value: 10 }, { id: "b", label: "B", value: 2 },
      ],
    });
    chart.set_general_transition_duration(200);
    const before = chart.take_screenshot().toDataURL();
    series.set_data({ type: "funnel", stages: [
      { id: "a", label: "A", value: 10 }, { id: "b", label: "B", value: 10 },
    ] });
    window.__layout_motion = { chart, host, before };
    return { active: chart.wasm.wants_animation(), scheduled: chart.anim_frame !== null };
  });
  expect(started).toEqual({ active: true, scheduled: true });
  await expect.poll(() => page.evaluate(() => window.__layout_motion.chart.wasm.wants_animation())).toBe(false);
  const after = await page.evaluate(() => {
    const { chart, host, before } = window.__layout_motion;
    const after = chart.take_screenshot().toDataURL();
    const stopped = chart.anim_frame === null;
    chart.remove(); host.remove(); delete window.__layout_motion;
    return { before, after, stopped };
  });
  expect(after.stopped).toBe(true);
  const beforePixels = PNG.sync.read(Buffer.from(after.before.split(",")[1], "base64"));
  const afterPixels = PNG.sync.read(Buffer.from(after.after.split(",")[1], "base64"));
  let changed = 0;
  for (let index = 0; index < beforePixels.data.length; index += 4) {
    if (beforePixels.data[index] !== afterPixels.data[index]
      || beforePixels.data[index + 1] !== afterPixels.data[index + 1]
      || beforePixels.data[index + 2] !== afterPixels.data[index + 2]) changed += 1;
  }
  expect(changed).toBeGreaterThan(100);
});
test("layout family fill interiors agree between Canvas2D and WebGPU", async ({ page, browserName }) => {
  test.skip(browserName !== "chromium", "This backend comparison requires WebGPU");
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const samples = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const cases = [
      ["funnel", { type: "funnel", stages: [{ id: "a", label: "A", value: 3 }, { id: "b", label: "B", value: 2 }] }, "stage"],
      ["treemap", { type: "hierarchy", nodes: [{ id: "root", parent: null, label: "Root", value: null }, { id: "leaf", parent: "root", label: "Leaf", value: 3 }] }, "node"],
      ["sankey", { type: "flow", nodes: [{ id: "a", label: "A" }, { id: "b", label: "B" }], links: [{ source: "a", target: "b", value: 3 }] }, "node"],
      ["sunburst", { type: "hierarchy", nodes: [{ id: "root", parent: null, label: "Root", value: null }, { id: "leaf", parent: "root", label: "Leaf", value: 3 }] }, "node"],
    ];
    const result = [];
    for (const [kind, data, element] of cases) {
      const frames = [];
      for (const backend of ["canvas2d", "webgpu"]) {
        const host = document.createElement("div");
        Object.assign(host.style, { width: "400px", height: "300px" });
        document.body.appendChild(host);
        const chart = await create_chart(host, { backend, autoSize: false,
          __force_webgpu_fallback_adapter: true,
          initialPane: { horizontal_domain: { type: "layout" } } });
        try {
          chart.add_layout_series(kind, { pane: 0, color: "#4682b4" }, data);
          let point = null;
          for (let y = 15; y < 285 && point === null; y += 5) {
            for (let x = 15; x < 385 && point === null; x += 5) {
              const hit = chart.layout_hit_test(0, x, y);
              if (hit?.element !== element) continue;
              if ([[x - 2, y], [x + 2, y], [x, y - 2], [x, y + 2]].every(([px, py]) =>
                chart.layout_hit_test(0, px, py)?.id === hit.id)) point = { x, y };
            }
          }
          frames.push({ backend: chart.backend(), point, png: chart.take_screenshot().toDataURL() });
        } finally { chart.remove(); host.remove(); }
      }
      result.push({ kind, frames });
    }
    return result;
  });
  for (const { kind, frames } of samples) {
    expect(frames.map((frame) => frame.backend)).toEqual(["canvas2d", "webgpu"]);
    expect(frames[0].point, `${kind} interior hit`).not.toBeNull();
    expect(frames[1].point).toEqual(frames[0].point);
    const images = frames.map(({ png }) => PNG.sync.read(Buffer.from(png.split(",")[1], "base64")));
    const { x, y } = frames[0].point;
    const offset = (y * images[0].width + x) * 4;
    for (let channel = 0; channel < 4; channel++) {
      expect(Math.abs(images[0].data[offset + channel] - images[1].data[offset + channel]),
        `${kind} interior channel ${channel}`).toBeLessThanOrEqual(3);
    }
  }
});
test("translucent polar fill has matching interior pixels on Canvas2D and WebGPU", async ({ page, browserName }) => {
  test.skip(browserName !== "chromium", "This backend comparison requires WebGPU");
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const captures = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const frames = [];
    for (const backend of ["canvas2d", "webgpu"]) {
      const host = document.createElement("div");
      Object.assign(host.style, { width: "400px", height: "400px" });
      document.body.appendChild(host);
      const chart = await create_chart(host, {
        backend, autoSize: false, __force_webgpu_fallback_adapter: true,
        initialPane: { horizontal_domain: { type: "polar" } },
      });
      try {
        chart.add_axis({ id: "angle", pane: 0, dimension: "angle", scale: "angular_category", visible: false });
        chart.add_axis({ id: "radius", pane: 0, dimension: "radius", scale: "radial_linear", visible: false });
        const pie = chart.add_series("pie", {
          pane: 0, x_axis_id: "angle", y_axis_id: "radius", fill_opacity: 0.5,
        });
        pie.set_data([{ id: "a", x: "A", y: 1 }]);
        frames.push({ backend: chart.backend(), png: chart.take_screenshot().toDataURL() });
      } finally {
        chart.remove();
        host.remove();
      }
    }
    return frames;
  });
  expect(captures.map((frame) => frame.backend)).toEqual(["canvas2d", "webgpu"]);
  const images = captures.map(({ png }) => PNG.sync.read(Buffer.from(png.split(",")[1], "base64")));
  expect(images[0].width).toBe(images[1].width);
  expect(images[0].height).toBe(images[1].height);
  const background = Array.from(images[0].data.subarray(0, 3));
  for (const [x, y] of [[200, 200], [200, 130], [240, 175], [160, 175]]) {
    const offset = (y * images[0].width + x) * 4;
    const canvas = Array.from(images[0].data.subarray(offset, offset + 4));
    const gpu = Array.from(images[1].data.subarray(offset, offset + 4));
    expect(canvas.slice(0, 3), `${x},${y} should be inside the polar fill`).not.toEqual(background);
    for (let channel = 0; channel < 4; channel += 1) {
      expect(Math.abs(canvas[channel] - gpu[channel]), `${x},${y} channel ${channel}: ${canvas} vs ${gpu}`).toBeLessThanOrEqual(3);
    }
  }
});

test("general charts can own the first pane and failed creation leaves no host resources", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.width = "640px";
    host.style.height = "320px";
    document.body.appendChild(host);
    const chart = await create_chart(host, {
      backend: "canvas2d",
      autoSize: false,
      initialPane: { horizontal_domain: { type: "category", scale: "point" } },
    });
    const initial = {
      pane_count: chart.panes().length,
      series_count: chart.panes()[0].get_series().length,
      aria_label: host.getAttribute("aria-label"),
      domain: chart.export_state().panes[0].horizontal_domain,
    };
    const initial_pane = chart.panes()[0];
    initial.retired = chart.remove_pane(0);
    try {
      initial_pane.pane_index();
      initial.old_handle_stale = false;
    } catch (error) {
      initial.old_handle_stale = error.code === "stale_handle";
    }
    initial.replacement_schema = chart.export_state().schema_version;
    initial.replacement_is_not_removable = chart.remove_pane(0) === false;
    const first_financial = chart.addSeries("line");
    first_financial.setData([
      { time: 1, value: 10 },
      { time: 2, value: 12 },
    ]);
    const second_financial = chart.addSeries("area");
    second_financial.setData([
      { time: 1, value: 9 },
      { time: 2, value: 11 },
    ]);
    initial.financial_after_retirement = {
      first_id: first_financial.id,
      second_id: second_financial.id,
      pane_series: chart.panes()[0].get_series().map((series) => series.id),
      series_order: chart.series_order().map((series) => series.id),
      first_value: first_financial.data_by_index(1, 0)?.value,
      second_value: second_financial.data_by_index(1, 0)?.value,
    };
    chart.remove();

    const rejected_host = document.createElement("div");
    rejected_host.style.width = "320px";
    rejected_host.style.height = "180px";
    document.body.appendChild(rejected_host);
    let rejected = false;
    try {
      await create_chart(rejected_host, {
        backend: "canvas2d",
        initialPane: { horizontal_domain: { type: "unsupported" } },
      });
    } catch (error) {
      rejected = true;
      rejected_host.dataset.errorName = error.name;
      rejected_host.dataset.errorCode = error.code;
    }
    const failed = {
      rejected,
      child_count: rejected_host.childElementCount,
      inline_position: rejected_host.style.position,
      error_name: rejected_host.dataset.errorName,
      error_code: rejected_host.dataset.errorCode,
      role: rejected_host.getAttribute("role"),
      aria_label: rejected_host.getAttribute("aria-label"),
    };
    const late_rejected_host = document.createElement("div");
    late_rejected_host.style.cssText = "position: static !important; width: 320px; height: 180px";
    late_rejected_host.setAttribute("role", "region");
    late_rejected_host.setAttribute("aria-label", "Consumer chart host");
    document.body.appendChild(late_rejected_host);
    let late_rejected = false;
    try {
      const late_options = { backend: "canvas2d" };
      Object.defineProperty(late_options, "localization", {
        enumerable: true,
        get() { throw new Error("late creation failure"); },
      });
      await create_chart(late_rejected_host, late_options);
    } catch {
      late_rejected = true;
    }
    const late_failed = {
      rejected: late_rejected,
      child_count: late_rejected_host.childElementCount,
      inline_position: late_rejected_host.style.getPropertyValue("position"),
      inline_position_priority: late_rejected_host.style.getPropertyPriority("position"),
      role: late_rejected_host.getAttribute("role"),
      aria_label: late_rejected_host.getAttribute("aria-label"),
    };
    const disposed_host = document.createElement("div");
    disposed_host.style.cssText = "width: 320px; height: 180px";
    document.body.appendChild(disposed_host);
    const disposed_chart = await create_chart(disposed_host, { backend: "canvas2d", autoSize: false });
    disposed_host.setAttribute("role", "complementary");
    disposed_host.setAttribute("aria-label", "User changed chart label");
    disposed_host.style.setProperty("position", "sticky", "important");
    disposed_chart.remove();
    const disposed = {
      child_count: disposed_host.childElementCount,
      inline_position: disposed_host.style.getPropertyValue("position"),
      inline_position_priority: disposed_host.style.getPropertyPriority("position"),
      role: disposed_host.getAttribute("role"),
      aria_label: disposed_host.getAttribute("aria-label"),
    };
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position: static !important; width: 320px; height: 180px";
    restored_host.setAttribute("role", "region");
    restored_host.setAttribute("aria-label", "Existing chart host");
    document.body.appendChild(restored_host);
    const restored_chart = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored_chart.remove();
    const restored = {
      child_count: restored_host.childElementCount,
      inline_position: restored_host.style.getPropertyValue("position"),
      inline_position_priority: restored_host.style.getPropertyPriority("position"),
      role: restored_host.getAttribute("role"),
      aria_label: restored_host.getAttribute("aria-label"),
    };
    const first_add_after_retirement = async (add) => {
      const branch_host = document.createElement("div");
      branch_host.style.cssText = "width: 320px; height: 180px";
      document.body.appendChild(branch_host);
      const branch_chart = await create_chart(branch_host, {
        backend: "canvas2d",
        autoSize: false,
        initialPane: { horizontal_domain: { type: "category", scale: "band" } },
      });
      branch_chart.remove_pane(0);
      const added = add(branch_chart);
      const ids = branch_chart.panes()[0].get_series().map((series) => series.id);
      branch_chart.remove();
      branch_host.remove();
      return { added: added.id, ids };
    };
    const analogous_first_adds = {
      footprint: await first_add_after_retirement((branch_chart) => branch_chart.addSeries("footprint")),
      feature: await first_add_after_retirement((branch_chart) => branch_chart.addSeries("grouped_bars")),
      custom: await first_add_after_retirement((branch_chart) => branch_chart.add_custom_series({
        price_value_builder: () => [1],
        render() {},
      })),
    };
    host.remove();
    rejected_host.remove();
    late_rejected_host.remove();
    disposed_host.remove();
    restored_host.remove();
    return { initial, failed, late_failed, disposed, restored, analogous_first_adds };
  });

  expect(result).toEqual({
    initial: {
      pane_count: 1,
      series_count: 0,
      aria_label: "General chart",
      domain: { Category: { scale: "Point" } },
      retired: true,
      old_handle_stale: true,
      replacement_schema: 1,
      replacement_is_not_removable: true,
      financial_after_retirement: {
        first_id: 0,
        second_id: 1,
        pane_series: [0, 1],
        series_order: [0, 1],
        first_value: 12,
        second_value: 11,
      },
    },
    failed: {
      rejected: true,
      child_count: 0,
      inline_position: "",
      error_name: "AerisChartsError",
      error_code: "invalid_options",
      role: null,
      aria_label: null,
    },
    late_failed: {
      rejected: true,
      child_count: 0,
      inline_position: "static",
      inline_position_priority: "important",
      role: "region",
      aria_label: "Consumer chart host",
    },
    disposed: {
      child_count: 0,
      inline_position: "sticky",
      inline_position_priority: "important",
      role: "complementary",
      aria_label: "User changed chart label",
    },
    restored: {
      child_count: 0,
      inline_position: "static",
      inline_position_priority: "important",
      role: "region",
      aria_label: "Existing chart host",
    },
    analogous_first_adds: {
      footprint: { added: 0, ids: [0] },
      feature: { added: 0, ids: [0] },
      custom: { added: 0, ids: [0] },
    },
  });
});

test("pie and donut use the public category path with nested option updates and exact hits", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "400px", height: "400px" });
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    try {
      const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "polar" } });
      const index = pane.pane_index();
      chart.add_axis({ id: "angle", pane: index, dimension: "angle", scale: "angular_category", visible: false });
      chart.add_axis({ id: "radius", pane: index, dimension: "radius", scale: "radial_linear", visible: false });
      const pie = chart.add_series("pie", {
        pane: index, x_axis_id: "angle", y_axis_id: "radius",
        polar: { inner_radius: 0.35, outer_radius: 0.9 },
      });
      pie.set_data([{ id: "a", x: "A", y: 3 }, { id: "b", x: "B", y: 1 }]);
      pie.apply_options({ polar: { pad_angle: 0.05 } });
      const polar = pie.options().polar;
      const hits = [];
      for (let y = 30; y < 390; y += 12) {
        for (let x = 30; x < 390; x += 12) {
          const hit = chart.general_hit_test(index, x, y);
          if (hit?.series === pie.id) hits.push(hit.row);
        }
      }
      const snapshot = chart.export_state();
      return {
        polar,
        rows: [...new Set(hits)].sort(),
        exported: snapshot.series.at(-1).polar,
        screenshot: chart.take_screenshot().toDataURL().length > 100,
      };
    } finally {
      chart.remove();
      host.remove();
    }
  });
  expect(result.polar).toMatchObject({ inner_radius: 0.35, outer_radius: 0.9, pad_angle: 0.05 });
  expect(result.exported).toMatchObject(result.polar);
  expect(result.rows).toEqual([0, 1]);
  expect(result.screenshot).toBe(true);
});

test("polar slices expose category values and keyboard selection through the accessibility layer", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.evaluate(async () => {
    const { create_chart, enable_accessibility } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.id = "polar-keyboard-host";
    Object.assign(host.style, { position: "fixed", width: "420px", height: "420px", left: "0", top: "0" });
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(420, 420, 1);
    const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "polar" } });
    const index = pane.pane_index();
    chart.add_axis({ id: "polar-key-angle", pane: index, dimension: "angle", scale: "angular_category", visible: false });
    chart.add_axis({ id: "polar-key-radius", pane: index, dimension: "radius", scale: "radial_linear", visible: false });
    const pie = chart.add_series("pie", {
      pane: index, x_axis_id: "polar-key-angle", y_axis_id: "polar-key-radius", title: "Regional share",
    });
    pie.set_data([
      { id: "north", x: "North", y: 2 },
      { id: "south", x: "South", y: 3 },
      { id: "west", x: "West", y: 5 },
    ]);
    const accessibility = enable_accessibility(chart, { chart_title: "Polar keyboard chart", data_scope: "all" });
    window.__polar_keyboard = { chart, host, pie, accessibility };
  });

  const layer = page.locator("#polar-keyboard-host .aeris_charts-a11y-layer").last();
  await layer.focus();
  await page.keyboard.press("Home");
  await page.keyboard.press("ArrowRight");
  const region = layer.locator(".aeris_charts-a11y-live-region");
  await expect(region).toContainText("South");
  await expect(region).toContainText("Point 2 of 3");
  await page.keyboard.press("Enter");
  await expect(region).toContainText("Selected Regional share");
  expect(await page.evaluate(() => window.__polar_keyboard.chart.general_selected_hit()?.row_id)).toBe("south");
  await page.keyboard.press("Escape");
  expect(await page.evaluate(() => window.__polar_keyboard.chart.general_selected_hit())).toBeNull();
  expect(await page.evaluate(() => window.__polar_keyboard.pie.accessibility_snapshot(0, 3).items.map((item) => item.x_label)))
    .toEqual(["North", "South", "West"]);
  await page.evaluate(() => {
    window.__polar_keyboard.accessibility.detach();
    window.__polar_keyboard.chart.remove();
    window.__polar_keyboard.host.remove();
    delete window.__polar_keyboard;
  });
});

test("radar resolves automatic polar domains and renders from public category rows", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "400px", height: "400px" });
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    try {
      const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "polar" } });
      const index = pane.pane_index();
      chart.add_axis({ id: "angle", pane: index, dimension: "angle", scale: "angular_category", visible: false });
      chart.add_axis({ id: "radius", pane: index, dimension: "radius", scale: "radial_linear", visible: false });
      const radar = chart.add_series("radar", {
        pane: index, x_axis_id: "angle", y_axis_id: "radius",
        title: "Strength", point_markers: true,
      });
      radar.set_data([
        { id: "n", x: "North", y: 4 },
        { id: "e", x: "East", y: 2 },
        { id: "s", x: "South", y: 3 },
        { id: "w", x: "West", y: 1 },
      ]);
      const rows = new Set();
      for (let y = 30; y < 390; y += 12) {
        for (let x = 30; x < 390; x += 12) {
          const hit = chart.general_hit_test(index, x, y);
          if (hit?.series === radar.id) rows.add(hit.row);
        }
      }
      return {
        rows: [...rows].sort(),
        legend: chart.general_legend_snapshot(index).items[0].kind,
        screenshot: chart.take_screenshot().toDataURL().length > 100,
      };
    } finally {
      chart.remove();
      host.remove();
    }
  });
  expect(result.rows).toEqual([0, 1, 2, 3]);
  expect(result.legend).toBe("radar");
  expect(result.screenshot).toBe(true);
});

test("polar area uses value-scaled sectors through the public chart API", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "400px", height: "400px" });
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    try {
      const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "polar" } });
      const index = pane.pane_index();
      chart.add_axis({ id: "angle", pane: index, dimension: "angle", scale: "angular_category", visible: false });
      chart.add_axis({ id: "radius", pane: index, dimension: "radius", scale: "radial_linear", visible: false });
      const area = chart.add_series("polar_area", {
        pane: index, x_axis_id: "angle", y_axis_id: "radius",
        polar: { inner_radius: 0.2, outer_radius: 0.9, pad_angle: 0.05 },
      });
      area.set_data([
        { id: "a", x: "A", y: 4 },
        { id: "b", x: "B", y: 2 },
        { id: "c", x: "C", y: 0 },
        { id: "d", x: "D", y: null },
      ]);
      const rows = new Set();
      for (let y = 30; y < 390; y += 12) {
        for (let x = 30; x < 390; x += 12) {
          const hit = chart.general_hit_test(index, x, y);
          if (hit?.series === area.id) rows.add(hit.row);
        }
      }
      return {
        rows: [...rows].sort(),
        polar: area.options().polar,
        legend: chart.general_legend_snapshot(index).items[0].kind,
        screenshot: chart.take_screenshot().toDataURL().length > 100,
      };
    } finally {
      chart.remove();
      host.remove();
    }
  });
  expect(result.rows).toEqual([0, 1]);
  expect(result.polar).toMatchObject({ inner_radius: 0.2, outer_radius: 0.9, pad_angle: 0.05 });
  expect(result.legend).toBe("polar_area");
  expect(result.screenshot).toBe(true);
});

test("radial bars use the public polar category path and exact hits", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "400px", height: "400px" });
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    try {
      const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "polar" } });
      const index = pane.pane_index();
      chart.add_axis({ id: "angle", pane: index, dimension: "angle", scale: "angular_category", visible: false });
      chart.add_axis({ id: "radius", pane: index, dimension: "radius", scale: "radial_linear", visible: false });
      const bars = chart.add_series("radial_bar", {
        pane: index, x_axis_id: "angle", y_axis_id: "radius",
        polar: { inner_radius: 0.2, outer_radius: 0.9, pad_angle: 0.05 },
      });
      bars.set_data([{ id: "a", x: "A", y: 4 }, { id: "b", x: "B", y: 2 }, { id: "c", x: "C", y: 0 }]);
      const rows = new Set();
      for (let y = 30; y < 390; y += 12) {
        for (let x = 30; x < 390; x += 12) {
          const hit = chart.general_hit_test(index, x, y);
          if (hit?.series === bars.id) rows.add(hit.row);
        }
      }
      return {
        rows: [...rows].sort(),
        legend: chart.general_legend_snapshot(index).items[0].kind,
        screenshot: chart.take_screenshot().toDataURL().length > 100,
      };
    } finally {
      chart.remove();
      host.remove();
    }
  });
  expect(result.rows).toEqual([0, 1]);
  expect(result.legend).toBe("radial_bar");
  expect(result.screenshot).toBe(true);
});

test("general row styles survive object updates, typed replacement, and V2 restore", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "640px", height: "360px" });
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    try {
      const pane = chart.add_pane({
        preserve_empty: true,
        horizontal_domain: { type: "category", scale: "band" },
      });
      chart.add_axis({ id: "color-x", pane: pane.pane_index(), dimension: "x", scale: "band" });
      chart.add_axis({ id: "color-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
      const bars = chart.add_series("column", {
        pane: pane.pane_index(), x_axis_id: "color-x", y_axis_id: "color-y",
        bar_corner_radius: 4,
      });
      bars.set_data([
        { id: "a", x: "A", y: 3, color: "#ff0000" },
        { id: "b", x: "B", y: 5, color: "#00ff00" },
      ]);
      const initial = chart.export_state().datasets[0].colors;
      const colored = chart.take_screenshot().toDataURL();
      bars.update_data([{ id: "b", x: "B", y: 6, color: "#0000ff" }]);
      const updated = chart.export_state().datasets[0].colors;
      const restored = chart.export_state();
      bars.set_data_typed({
        categories: ["A", "B"], category_indices: new Uint32Array([0, 1]),
        y: new Float64Array([3, 5]), colors: ["#ff00ff", null],
      });
      const typed = chart.export_state().datasets[0].colors;
      const points_pane = chart.add_pane({
        preserve_empty: true,
        horizontal_domain: { type: "continuous", scale: "linear" },
      });
      chart.add_axis({ id: "point-x", pane: points_pane.pane_index(), dimension: "x", scale: "linear" });
      chart.add_axis({ id: "point-y", pane: points_pane.pane_index(), dimension: "y", scale: "linear" });
      const points = chart.add_series("scatter", {
        pane: points_pane.pane_index(), x_axis_id: "point-x", y_axis_id: "point-y",
      });
      points.set_data_typed({
        x: new Float64Array([1, 2]), y: new Float64Array([2, 3]),
        colors: ["#112233", null], symbols: ["diamond", "square"],
      });
      const numeric_typed = chart.export_state().datasets[1].colors;
      const numeric_symbols = chart.export_state().datasets[1].symbols;
      points.set_data([{ x: 1, y: 2, symbol: "triangle" }, { x: 2, y: 3, symbol: "square" }]);
      const object_symbols = chart.export_state().datasets[1].symbols;
      const restored_host = document.createElement("div");
      Object.assign(restored_host.style, { width: "640px", height: "360px" });
      document.body.appendChild(restored_host);
      const restored_chart = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
      let round_trip;
      try {
        restored_chart.import_state(restored);
        round_trip = restored_chart.export_state().datasets[0].colors;
      } finally {
        restored_chart.remove();
        restored_host.remove();
      }
      return { initial, updated, round_trip, typed, numeric_typed, numeric_symbols, object_symbols, colored: colored.length > 100 };
    } finally {
      chart.remove();
      host.remove();
    }
  });
  expect(result.initial).toEqual(["#ff0000ff", "#00ff00ff"]);
  expect(result.updated).toEqual(["#ff0000ff", "#0000ffff"]);
  expect(result.round_trip).toEqual(result.updated);
  expect(result.typed).toEqual(["#ff00ffff", null]);
  expect(result.numeric_typed).toEqual(["#112233ff", null]);
  expect(result.numeric_symbols).toEqual(["diamond", "square"]);
  expect(result.object_symbols).toEqual(["triangle", "square"]);
  expect(result.colored).toBe(true);
});

test("general keyboard focus keeps series and explicit row identity across reorder and relayout", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "width: 720px; height: 420px";
    document.body.appendChild(host);
    const chart = await create_chart(host, {
      backend: "canvas2d",
      autoSize: false,
      initialPane: { horizontal_domain: { type: "continuous" } },
    });
    const pane = chart.panes()[0];
    chart.addAxis({ id: "x", pane: 0, dimension: "x", scale: "linear" });
    chart.addAxis({ id: "y", pane: 0, dimension: "y", scale: "linear" });
    const add = (title, prefix, offset) => {
      const series = chart.addSeries("scatter", {
        pane: 0,
        x_axis_id: "x",
        y_axis_id: "y",
        title,
      });
      series.setData([
        { id: `${prefix}0`, x: 1, y: offset + 1 },
        { id: `${prefix}1`, x: 2, y: offset + 2 },
        { id: `${prefix}2`, x: 3, y: offset + 3 },
      ]);
      return series;
    };
    const a = add("A", "a", 0);
    const b = add("B", "b", 10);
    const c = add("C", "c", 20);
    const accessibility = chart.accessibility();
    accessibility.refresh();
    accessibility.focus(0);
    for (const key of ["ArrowDown", "ArrowDown", "ArrowRight", "ArrowRight"]) {
      document.activeElement.dispatchEvent(new KeyboardEvent("keydown", {
        key, bubbles: true, cancelable: true,
      }));
    }
    await new Promise((resolve, reject) => {
      let frames = 0;
      const wait_for_focus = () => {
        const hit = chart.general_accessibility_focused_hit();
        const live = host.querySelector(".aeris_charts-a11y-live-region")?.textContent ?? "";
        if (hit?.series === c.id && hit?.row_id === "c1" && live.includes("C")) {
          resolve();
        } else if (++frames >= 120) {
          reject(new Error("general accessibility focus did not settle after keyboard navigation"));
        } else {
          requestAnimationFrame(wait_for_focus);
        }
      };
      wait_for_focus();
    });
    const focused = () => chart.general_accessibility_focused_hit();
    const before = focused();
    const before_live = host.querySelector(".aeris_charts-a11y-live-region")?.textContent ?? "";
    const reordered = chart.set_general_series_order([c, b, a], 0);
    chart.resize(760, 440, 1);
    chart.addAxis({ id: "y2", pane: 0, dimension: "y", scale: "linear" });
    const after = focused();
    const after_live = host.querySelector(".aeris_charts-a11y-live-region")?.textContent ?? "";
    document.activeElement.dispatchEvent(new KeyboardEvent("keydown", {
      key: "ArrowLeft", bubbles: true, cancelable: true,
    }));
    const after_key = focused();
    const focus_chrome = chart.take_screenshot().toDataURL();
    chart.remove();
    host.remove();
    return {
      ids: { a: a.id, b: b.id, c: c.id },
      reordered,
      before,
      after,
      after_key,
      before_live,
      after_live,
      focus_chrome_size: focus_chrome.length,
    };
  });
  expect(result.reordered).toBe(true);
  expect(result.before).toMatchObject({ series: result.ids.c, row_id: "c1" });
  expect(result.after).toEqual(result.before);
  expect(result.after_key).toMatchObject({ series: result.ids.c, row_id: "c0" });
  expect(result.before_live).toContain("C");
  expect(result.after_live).toContain("C");
  expect(result.focus_chrome_size).toBeGreaterThan(100);
});

test("general dashboard showcases every catalog example", async ({ page, browserName }) => {
  const page_errors = [];
  page.on("pageerror", (error) => page_errors.push(error.message));
  const backend_query = browserName === "chromium" ? "" : "&backend=canvas2d";
  await page.goto(`/?theme=dark&demo=general${backend_query}`);
  await page.waitForFunction(() => window.__generalDashboard?.ready === true);
  await expect(page.locator("#general_workspace")).toBeVisible();
  await expect(page.locator("#chart_wrap")).toBeHidden();
  await expect(page.locator("#general_workspace .general-chart-card").first()).toHaveAttribute("data-mounted", "true");

  const result = await page.evaluate(() => ({
    errors: window.__generalDashboard.errors,
    summary: window.__generalDashboard.summary,
    active: window.__generalDashboard.active_summary(),
    cards: document.querySelectorAll("#general_workspace .general-chart-card").length,
    runtime: document.getElementById("general_runtime_badge")?.textContent,
    mode: document.getElementById("workspace")?.dataset.demoMode,
  }));

  const total = general_catalog.examples.length;
  expect(page_errors).toEqual([]);
  expect(result.errors).toEqual([]);
  expect(result.cards).toBe(total);
  expect(result.mode).toBe("general");
  expect(result.active.length).toBeGreaterThan(0);
  expect(result.active.length).toBeLessThan(total);
  if (browserName === "chromium") {
    expect(result.runtime).toContain("WebGPU");
    expect(result.active.every((entry) => entry.backend === "webgpu")).toBe(true);
    expect(result.active.every((entry) => entry.backend_status.active_backend === "webgpu")).toBe(true);
  } else {
    expect(result.runtime).toContain("Canvas2D");
    expect(result.active.every((entry) => entry.backend === "canvas2d")).toBe(true);
  }
  expect(result.active.every((entry) => entry.pane_count === 1 && entry.pane_index === 0)).toBe(true);
  expect(result.summary.map((entry) => entry.id)).toEqual(general_catalog.examples.map((example) => example.id));
  // One catalog covers every general series and layout kind, so both hosts showcase all of them.
  expect(new Set(result.summary.flatMap((entry) => entry.series_kinds))).toEqual(new Set([
    "xy_line", "xy_area", "range_area", "range_bar", "error_bar", "column", "histogram", "horizontal_bar",
    "box_plot", "heatmap_grid", "scatter", "bubble", "pie", "radar", "polar_area", "radial_bar",
    "waterfall", "bullet",
    "funnel", "treemap", "sankey", "sunburst", "gantt", "calendar_heatmap", "marimekko",
    // Complete-build statistics, gauge, relationship, hierarchy, map and 3D families; their cards
    // load the complete entry, so they render on the standard demo page too.
    "violin", "density_curve", "ridgeline", "strip_plot", "beeswarm", "dot_plot",
    "ecdf", "qq_plot", "hexbin", "contour", "parallel_coordinates", "scatter_matrix",
    "gauge", "chord", "tree", "dendrogram", "circle_packing", "icicle", "network", "venn", "word_cloud",
    "choropleth", "bubble_map", "flow_map", "bar_3d", "scatter_3d", "line_3d", "surface_3d",
  ]));

  const first_host = page.locator("#general_workspace .general-chart-host").first();
  await first_host.hover();
  const scroll_before = await page.locator("#general_workspace").evaluate((element) => element.scrollTop);
  await page.mouse.wheel(0, 420);
  await expect.poll(() => page.locator("#general_workspace").evaluate((element) => element.scrollTop))
    .toBeGreaterThan(scroll_before);

  await page.getByRole("button", { name: "Bars" }).click();
  await expect(page.locator("#general_workspace .general-chart-card:not([hidden])"))
    .toHaveCount(general_catalog.examples.filter((example) => example.category === "bar").length);
  await page.getByRole("button", { name: "All" }).click();
  await expect(page.locator("#general_workspace .general-chart-card:not([hidden])")).toHaveCount(total);
  const first_card = page.locator("#general_workspace .general-chart-card").first();
  // Every card paints, including complete-only families, whichever build the page itself loaded.
  for (const card of await page.locator("#general_workspace .general-chart-card").all()) {
    await card.scrollIntoViewIfNeeded();
    await expect(card).toHaveAttribute("data-mounted", "true");
  }
  expect(await page.evaluate(() => window.__generalDashboard.errors)).toEqual([]);
  await page.waitForTimeout(500);
  // Charts scrolled past stay mounted, so scrolling back never shows a blank card.
  await expect(first_card).toHaveAttribute("data-mounted", "true");
  await first_card.scrollIntoViewIfNeeded();
  await expect(first_card).toHaveAttribute("data-mounted", "true");
  // Cards carry only the chart and its legend: no header, description, or status footer.
  expect(await page.locator("#general_workspace .general-chart-card h2, #general_workspace .general-chart-card p").count()).toBe(0);

  // The Aeris Terminal logo belongs to financial charts only; no general card carries it.
  expect(await page.locator("#general_workspace .aeris_charts-attribution-logo").count()).toBe(0);
  expect(await page.locator('#general_workspace a[href^="https://aeristerminal.com"]').count()).toBe(0);
  expect(await page.locator("#general_workspace .general-chart-host img").count()).toBe(0);
  expect(await page.locator("#general_workspace .general-chart-host svg").count()).toBe(0);
  expect(await page.locator("#general_workspace .general-chart-host").evaluateAll((hosts) =>
    hosts.every((host) => !/Aeris Terminal|powered by/i.test(host.textContent ?? "")))).toBe(true);

  await page.getByRole("button", { name: "Financial" }).click();
  await expect(page.locator("#chart_wrap")).toBeVisible();
  await expect(page.locator("#general_workspace")).toBeHidden();
});

async function mount_revenue_line(page, chart_options) {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.evaluate(async (chart_options) => {
    const { create_chart, create_general_legend } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "400px", height: "300px" });
    const legend_host = document.createElement("div");
    legend_host.id = "revenue_legend";
    document.body.replaceChildren(host, legend_host);
    const chart = await create_chart(host, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "category", scale: "point" } },
      ...chart_options,
    });
    chart.add_axis({ id: "x", pane: 0, dimension: "x", scale: "point" });
    chart.add_axis({ id: "y", pane: 0, dimension: "y", scale: "linear" });
    const series = chart.add_series("xy_line", { pane: 0, x_axis_id: "x", y_axis_id: "y", title: "Revenue" });
    series.set_data([{ x: "Q1", y: 12 }, { x: "Q2", y: 18 }, { x: "Q3", y: 15 }]);
    if (chart_options.generalLegend === undefined) create_general_legend(chart, legend_host, { pane: 0 });
    chart.render();
    window.__revenue = { chart, series, host };
  }, chart_options);
}

test("engine general legend toggles a series from a real pointer click", async ({ page }) => {
  await mount_revenue_line(page, { generalLegend: { visible: true } });
  const box = await page.evaluate(() => {
    const rect = window.__revenue.host.getBoundingClientRect();
    return { x: rect.x, y: rect.y, width: rect.width, height: rect.height };
  });
  await page.evaluate(() => {
    window.__legend_changes = 0;
    window.__revenue.chart.subscribe_general_legend_change(() => { window.__legend_changes += 1; });
  });
  // The single entry is centered in the legend lane at the bottom of the pane.
  let toggled = false;
  for (let offset = 4; offset <= 40 && !toggled; offset += 3) {
    await page.mouse.click(box.x + box.width / 2, box.y + box.height - offset);
    toggled = await page.evaluate(() => window.__revenue.series.options().visible === false);
  }
  expect(toggled).toBe(true);
  expect(await page.evaluate(() => window.__legend_changes)).toBeGreaterThan(0);
  expect(await page.evaluate(() => window.__revenue.chart.general_legend_snapshot(0).items[0].visible)).toBe(false);
});

test("engine top legend with offset receives real pointer input", async ({ page }) => {
  await mount_revenue_line(page, { generalLegend: { visible: true, position: "top", offset: 5 } });
  const box = await page.evaluate(() => {
    const rect = window.__revenue.host.getBoundingClientRect();
    return { x: rect.x, y: rect.y, width: rect.width };
  });
  let toggled = false;
  for (let offset = 10; offset <= 44 && !toggled; offset += 3) {
    await page.mouse.click(box.x + box.width / 2, box.y + offset);
    toggled = await page.evaluate(() => window.__revenue.series.options().visible === false);
  }
  expect(toggled).toBe(true);
  expect(await page.evaluate(() => window.__revenue.chart.general_legend_snapshot(0).items[0].visible)).toBe(false);
});
test("inset top-left engine legend overlays the plot and accepts canvas input", async ({ page }) => {
  await mount_revenue_line(page, { generalLegend: { visible: true, position: "insideTopLeft", offset: 8 } });
  const box = await page.evaluate(() => {
    const rect = window.__revenue.host.getBoundingClientRect();
    return { x: rect.x, y: rect.y };
  });
  let toggled = false;
  for (const y of [35, 42, 49, 56, 63]) {
    for (const x of [25, 35, 45, 55, 65]) {
      await page.mouse.click(box.x + x, box.y + y);
      toggled = await page.evaluate(() => window.__revenue.series.options().visible === false);
      if (toggled) break;
    }
    if (toggled) break;
  }
  expect(toggled).toBe(true);
});
test("outside side engine legends toggle through the public canvas input", async ({ page }) => {
  for (const position of ["left", "right"]) {
    await mount_revenue_line(page, { generalLegend: { visible: true, position, offset: 6 } });
    const box = await page.evaluate(() => {
      const rect = window.__revenue.host.getBoundingClientRect();
      return { x: rect.x, y: rect.y, width: rect.width, height: rect.height };
    });
    let toggled = false;
    for (const y of [140, 148, 156, 164]) {
      for (const distance of [20, 30, 40, 50, 60, 70, 80]) {
        const x = position === "left" ? distance : box.width - distance;
        await page.mouse.click(box.x + x, box.y + y);
        toggled = await page.evaluate(() => window.__revenue.series.options().visible === false);
        if (toggled) break;
      }
      if (toggled) break;
    }
    expect(toggled, `${position} legend did not receive a pointer click`).toBe(true);
  }
});
test("custom coordinate legend paints and toggles through canvas input", async ({ page }) => {
  for (const [position, right] of [
    [{ x: 200, y: 150 }, 200],
    [{ x: "75%", y: "50%" }, 300],
  ]) {
    await mount_revenue_line(page, { generalLegend: { visible: true, position, offset: 80 } });
    const box = await page.evaluate(() => {
      const rect = window.__revenue.host.getBoundingClientRect();
      return { x: rect.x, y: rect.y };
    });
    let toggled = false;
    for (const y of [132, 138, 144]) {
      for (const offset of [-10, 0, 10, 20]) {
        await page.mouse.click(box.x + right + offset, box.y + y);
        toggled = await page.evaluate(() => window.__revenue.series.options().visible === false);
        if (toggled) break;
      }
      if (toggled) break;
    }
    expect(toggled, `${JSON.stringify(position)} legend did not receive a pointer click`).toBe(true);
  }
});
test("custom legend crossing the Y axis claims its pointer click", async ({ page }) => {
  await mount_revenue_line(page, { generalLegend: { visible: true, position: { x: 70, y: 150 } } });
  const box = await page.evaluate(() => {
    const rect = window.__revenue.host.getBoundingClientRect();
    return { x: rect.x, y: rect.y, plot_left: window.__revenue.chart.panes()[0].get_geometry().left };
  });
  expect(box.plot_left).toBeGreaterThan(20);
  let toggled = false;
  for (const x of [20, 23, 26]) {
    for (const y of [132, 138, 144]) {
      await page.mouse.click(box.x + x, box.y + y);
      toggled = await page.evaluate(() => window.__revenue.series.options().visible === false);
      if (toggled) break;
    }
    if (toggled) break;
  }
  expect(toggled, "axis-strip legend entry did not receive a pointer click").toBe(true);
});
test("custom legend crossing into the next pane still toggles its source series", async ({ page }) => {
  await mount_revenue_line(page, { generalLegend: { visible: true, position: { x: 200, y: 150 } } });
  const bounds = await page.evaluate(() => {
    const { chart, host } = window.__revenue;
    chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "category", scale: "point" } });
    chart.render();
    const first = chart.panes()[0].get_geometry();
    const second = chart.panes()[1].get_geometry();
    chart.apply_options({ generalLegend: {
      visible: true, position: { x: 200, y: second.top - first.top + 20 },
    } });
    chart.render();
    const rect = host.getBoundingClientRect();
    return { x: rect.x, y: rect.y, second_top: second.top, first_top: first.top };
  });
  expect(bounds.second_top).toBeGreaterThan(bounds.first_top);
  let toggled = false;
  for (const x of [165, 175, 185, 195]) {
    for (const y of [bounds.second_top + 5, bounds.second_top + 10, bounds.second_top + 15]) {
      await page.mouse.click(bounds.x + x, bounds.y + y);
      toggled = await page.evaluate(() => window.__revenue.series.options().visible === false);
      if (toggled) break;
    }
    if (toggled) break;
  }
  expect(toggled, "cross-pane legend did not receive a pointer click").toBe(true);
});
test("default general legend toggles visibility with keyboard focus intact", async ({ page }) => {
  await mount_revenue_line(page, {});
  const first = page.locator("#revenue_legend");
  const button = first.getByRole("button", { name: "Hide Revenue" });
  await expect(button).toHaveAttribute("aria-pressed", "true");
  await button.focus();
  await page.keyboard.press("Space");
  const show = first.getByRole("button", { name: "Show Revenue" });
  await expect(show).toHaveAttribute("aria-pressed", "false");
  await expect(show).toBeFocused();
  await page.keyboard.press("Space");
  await expect(first.getByRole("button", { name: "Hide Revenue" })).toHaveAttribute("aria-pressed", "true");
});

test("polar legend shows bounded slice labels and paint colors after data changes", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart, create_general_legend } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "400px", height: "400px" });
    document.body.appendChild(host);
    const chart = await create_chart(host, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "polar" } },
    });
    let legend;
    try {
      chart.add_axis({ id: "angle", pane: 0, dimension: "angle", scale: "angular_category", visible: false });
      chart.add_axis({ id: "radius", pane: 0, dimension: "radius", scale: "radial_linear", visible: false });
      const pie = chart.add_series("pie", {
        pane: 0, x_axis_id: "angle", y_axis_id: "radius", title: "Allocation",
      });
      legend = create_general_legend(chart, host);
      pie.set_data([
        { id: "a", x: "A", y: 3, label: "Named A", color: "#f00" },
        { id: "b", x: "B", y: 1 },
        { id: "c", x: "C", y: 0 },
      ]);
      const first = {
        snapshot: chart.general_legend_snapshot(0).items[0].slices,
        labels: [...host.querySelectorAll('[role="listitem"]')].map((node) => node.textContent),
        red: [...host.querySelectorAll('[role="listitem"]')]
          .find((node) => node.textContent.startsWith("Named A"))
          ?.querySelector('[aria-hidden="true"]')?.style.backgroundColor,
      };
      pie.set_data([{ id: "a", x: "A", y: 0 }, { id: "b", x: "B", y: 2 }]);
      const second = {
        snapshot: chart.general_legend_snapshot(0).items[0].slices,
        labels: [...host.querySelectorAll('[role="listitem"]')].map((node) => node.textContent),
      };
      return { first, second };
    } finally {
      legend?.detach();
      chart.remove();
      host.remove();
    }
  });
  expect(result.first.snapshot.map((slice) => slice.label)).toEqual(["Named A", "B"]);
  expect(result.first.snapshot.map((slice) => slice.color)).toEqual(["#ff0000", "#48ae91"]);
  // The DOM list follows Recharts' default Legend itemSorter="value"; the snapshot keeps engine order.
  expect(result.first.labels).toEqual(["B: 1", "Named A: 3"]);
  expect(result.first.red).toBe("rgb(255, 0, 0)");
  expect(result.second.snapshot.map((slice) => slice.label)).toEqual(["B"]);
  expect(result.second.labels).toEqual(["B: 2"]);
});

test("polar callout labels paint through Canvas2D and WebGPU", async ({ page, browserName }) => {
  test.skip(browserName !== "chromium", "This backend comparison requires WebGPU");
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const captures = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const frames = [];
    for (const backend of ["canvas2d", "webgpu"]) {
      const host = document.createElement("div");
      Object.assign(host.style, { width: "400px", height: "400px" });
      document.body.appendChild(host);
      const chart = await create_chart(host, {
        backend, autoSize: false, __force_webgpu_fallback_adapter: true,
        initialPane: { horizontal_domain: { type: "polar" } },
      });
      try {
        chart.add_axis({ id: "angle", pane: 0, dimension: "angle", scale: "angular_category", visible: false });
        chart.add_axis({ id: "radius", pane: 0, dimension: "radius", scale: "radial_linear", visible: false });
        const pie = chart.add_series("pie", {
          pane: 0, x_axis_id: "angle", y_axis_id: "radius",
          polar: { inner_radius: 0.25, outer_radius: 0.65 },
        });
        pie.set_data(Array.from({ length: 8 }, (_, row) => ({
          id: `sector-${row}`, x: `Sector ${row}`, y: 1, label: `Sector ${row}`,
        })));
        const before = chart.take_screenshot().toDataURL();
        pie.apply_options({ data_labels: true });
        const after = chart.take_screenshot().toDataURL();
        frames.push({ backend: chart.backend(), before, after });
      } finally {
        chart.remove();
        host.remove();
      }
    }
    return frames;
  });
  expect(captures.map((frame) => frame.backend)).toEqual(["canvas2d", "webgpu"]);
  for (const frame of captures) {
    const before = PNG.sync.read(Buffer.from(frame.before.split(",")[1], "base64"));
    const after = PNG.sync.read(Buffer.from(frame.after.split(",")[1], "base64"));
    let changed = 0;
    for (let offset = 0; offset < before.data.length; offset += 4) {
      if (before.data[offset] !== after.data[offset]
        || before.data[offset + 1] !== after.data[offset + 1]
        || before.data[offset + 2] !== after.data[offset + 2]) changed += 1;
    }
    expect(changed, `${frame.backend} should paint labels and leaders`).toBeGreaterThan(100);
  }
});

test("opt-in general transitions repaint to rest and honor reduced motion", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "400px", height: "400px" });
    document.body.appendChild(host);
    const chart = await create_chart(host, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "polar" } },
    });
      chart.resize(400, 400, 1);
      chart.add_axis({ id: "angle", pane: 0, dimension: "angle", scale: "angular_category", visible: false });
      chart.add_axis({ id: "radius", pane: 0, dimension: "radius", scale: "radial_linear", visible: false });
      const pie = chart.add_series("pie", { pane: 0, x_axis_id: "angle", y_axis_id: "radius" });
      const rows = (a, b) => [{ id: "a", x: "A", y: a }, { id: "b", x: "B", y: b }];
      pie.set_data(rows(1, 3));
      const before = chart.take_screenshot().toDataURL();
      chart.set_general_transition_duration(120);
      pie.set_data(rows(3, 1));
      const active = chart.wasm.wants_animation();
      const saved = chart.export_state();
      const restored_host = document.createElement("div");
      Object.assign(restored_host.style, { width: "400px", height: "400px" });
      document.body.appendChild(restored_host);
      const restored_chart = await create_chart(restored_host, {
        backend: "canvas2d", autoSize: false,
        initialPane: { horizontal_domain: { type: "polar" } },
      });
      restored_chart.resize(400, 400, 1);
      restored_chart.import_state(saved);
      const persisted_duration = restored_chart.export_state().general_transition_duration_ms;
      const restored_idle = !restored_chart.wasm.wants_animation();
      restored_chart.remove(); restored_host.remove();
      await new Promise((resolve) => setTimeout(resolve, 220));
      const idle = chart.wasm.wants_animation();
      const after = chart.take_screenshot().toDataURL();
      pie.set_data(rows(3, 1));
      const unchanged_idle = !chart.wasm.wants_animation();
      let invalid = null;
      try { chart.set_general_transition_duration(-1); } catch (error) { invalid = error.code; }
      pie.set_data([...rows(3, 1), { id: "c", x: "C", y: 2 }]);
      const entry_active = chart.wasm.wants_animation();
      await new Promise((resolve) => setTimeout(resolve, 220));
      const entry_idle = chart.wasm.wants_animation();
      const entry_categories = pie.accessibility_snapshot(0, 3).items.map((item) => item.x_label);
      pie.set_data(rows(3, 1));
      const exit_active = chart.wasm.wants_animation();
      const exit_categories = pie.accessibility_snapshot(0, 3).items.map((item) => item.x_label);
      await new Promise((resolve) => setTimeout(resolve, 220));
      const exit_idle = chart.wasm.wants_animation();
      window.__transitionFixture = { chart, host, pie, rows };
      return { active, idle, changed: before !== after, unchanged_idle, invalid, entry_active, entry_idle, entry_categories, exit_active, exit_idle, exit_categories, persisted_duration, restored_idle };
  });
  expect(result).toEqual({
    active: true, idle: false, changed: true, unchanged_idle: true, invalid: "invalid_options",
    entry_active: true, entry_idle: false, entry_categories: ["A", "B", "C"],
    exit_active: true, exit_idle: false, exit_categories: ["A", "B"],
    persisted_duration: 120, restored_idle: true,
  });
  const interrupted_active = await page.evaluate(() => {
    const { chart, pie, rows } = window.__transitionFixture;
    chart.set_general_transition_duration(1000);
    pie.set_data(rows(1, 3));
    return chart.wasm.wants_animation();
  });
  expect(interrupted_active).toBe(true);
  await page.emulateMedia({ reducedMotion: "reduce" });
  await expect.poll(() => page.evaluate(() => window.__transitionFixture.chart.wasm.wants_animation())).toBe(false);
  const reduced_idle = await page.evaluate(() => {
    const { chart, host, pie, rows } = window.__transitionFixture;
    pie.set_data(rows(3, 1));
    const idle = !chart.wasm.wants_animation();
    chart.remove(); host.remove();
    delete window.__transitionFixture;
    return idle;
  });
  expect(reduced_idle).toBe(true);
});

test("pie row reorder moves slice hits and Canvas2D pixels", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:400px;height:400px";
    document.body.appendChild(host);
    const chart = await create_chart(host, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "polar" } },
    });
    chart.resize(400, 400, 1);
    chart.add_axis({ id: "angle-order", pane: 0, dimension: "angle", scale: "angular_category", visible: false });
    chart.add_axis({ id: "radius-order", pane: 0, dimension: "radius", scale: "radial_linear", visible: false });
    const pie = chart.add_series("pie", { pane: 0, x_axis_id: "angle-order", y_axis_id: "radius-order" });
    const rows = { a: { id: "a", x: "A", y: 1 }, b: { id: "b", x: "B", y: 1 }, c: { id: "c", x: "C", y: 1 } };
    pie.set_data([rows.a, rows.b, rows.c]);
    const geometry = chart.panes()[0].get_geometry();
    const radius = Math.min(geometry.width, geometry.height) * 0.24;
    // Recharts angles: 0 at three o'clock, increasing counter-clockwise.
    const hit = (degrees) => {
      const angle = degrees * Math.PI / 180;
      return chart.general_hit_test(
        0,
        geometry.width / 2 + Math.cos(angle) * radius,
        geometry.top + geometry.height / 2 - Math.sin(angle) * radius,
      )?.row_id ?? null;
    };
    const start = hit(60);
    const before = chart.take_screenshot().toDataURL();
    chart.set_general_transition_duration(200);
    pie.set_data([rows.c, rows.b, rows.a]);
    const started = performance.now();
    const active = chart.wasm.wants_animation();
    const initial = hit(60);
    chart.wasm.set_animation_time(started + 100);
    const middle = hit(180);
    const during = chart.take_screenshot().toDataURL();
    chart.wasm.set_animation_time(started + 200);
    const end = hit(300);
    const after = chart.take_screenshot().toDataURL();
    const idle = !chart.wasm.wants_animation();
    chart.remove();
    host.remove();
    return { start, initial, middle, end, active, idle, changed_mid: before !== during, changed_end: during !== after };
  });
  expect(result).toEqual({
    start: "a", initial: "a", middle: "a", end: "a",
    active: true, idle: true, changed_mid: true, changed_end: true,
  });
});

test("polar category row motion moves radial-bar hits and Canvas2D pixels", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:400px;height:400px";
    document.body.appendChild(host);
    const chart = await create_chart(host, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "polar" } },
    });
    chart.resize(400, 400, 1);
    chart.add_axis({ id: "angle-motion", pane: 0, dimension: "angle", scale: "angular_category", domain: ["A", "B", "C"], visible: false });
    chart.add_axis({ id: "radius-motion", pane: 0, dimension: "radius", scale: "radial_linear", domain: [0, 4], visible: false });
    const bars = chart.add_series("radial_bar", {
      pane: 0, x_axis_id: "angle-motion", y_axis_id: "radius-motion",
      polar: { inner_radius: 0.2, outer_radius: 0.9 },
    });
    const row = (x) => [{ id: "moving", x, y: 3 }];
    bars.set_data(row("A"));
    const geometry = chart.panes()[0].get_geometry();
    const cx = geometry.width / 2;
    const cy = geometry.top + geometry.height / 2;
    const ray = (degrees, radius) => {
      // Recharts polar angles: zero at three o'clock, counter-clockwise positive.
      const angle = degrees * Math.PI / 180;
      return chart.general_hit_test(0, cx + Math.cos(angle) * radius, cy - Math.sin(angle) * radius)?.row_id ?? null;
    };
    // Each category owns one concentric ring; the mean hit radius on a ray locates the row's ring.
    const ring = (degrees) => {
      let sum = 0;
      let count = 0;
      for (let radius = 0; radius < Math.min(geometry.width, geometry.height) / 2; radius += 1) {
        if (ray(degrees, radius) === "moving") {
          sum += radius;
          count += 1;
        }
      }
      return count ? sum / count : null;
    };
    const start = ring(45);
    const before = chart.take_screenshot().toDataURL();
    chart.set_general_transition_duration(200);
    bars.set_data(row("C"));
    const started = performance.now();
    const active = chart.wasm.wants_animation();
    const initial = ring(45);
    chart.wasm.set_animation_time(started + 100);
    const middle = ring(180);
    const during = chart.take_screenshot().toDataURL();
    chart.wasm.set_animation_time(started + 200);
    const end = ring(260);
    // A value of 3 on a 0..4 domain sweeps 270 degrees, so 315 degrees on its ring is empty.
    const beyond = ray(315, end);
    const after = chart.take_screenshot().toDataURL();
    const idle = !chart.wasm.wants_animation();
    chart.remove();
    host.remove();
    return {
      start, initial, middle, end, beyond, active, idle,
      changed_mid: before !== during, changed_end: during !== after,
    };
  });
  expect(result.start).not.toBeNull();
  expect(result.initial).toBeCloseTo(result.start, 5);
  expect(result.middle).toBeGreaterThan(result.start + 10);
  expect(result.end).toBeGreaterThan(result.middle + 10);
  expect(result.beyond).toBeNull();
  expect(result).toMatchObject({ active: true, idle: true, changed_mid: true, changed_end: true });
});

test("radar category reorder keeps a filled hit region while values morph", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:400px;height:400px";
    document.body.appendChild(host);
    const chart = await create_chart(host, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "polar" } },
    });
    chart.resize(400, 400, 1);
    chart.add_axis({ id: "radar-angle-motion", pane: 0, dimension: "angle", scale: "angular_category", visible: false });
    chart.add_axis({ id: "radar-radius-motion", pane: 0, dimension: "radius", scale: "radial_linear", domain: [0, 5], visible: false });
    const radar = chart.add_series("radar", {
      pane: 0, x_axis_id: "radar-angle-motion", y_axis_id: "radar-radius-motion",
    });
    const rows = {
      a: { id: "a", x: "A", y: 1 }, b: { id: "b", x: "B", y: 2 }, c: { id: "c", x: "C", y: 4 },
    };
    radar.set_data([rows.a, rows.b, rows.c]);
    const geometry = chart.panes()[0].get_geometry();
    const center = [geometry.width / 2, geometry.top + geometry.height / 2];
    const start_hit = chart.general_hit_test(0, center[0], center[1])?.series === radar.id;
    const before = chart.take_screenshot().toDataURL();
    chart.set_general_transition_duration(200);
    radar.set_data([rows.c, rows.b, rows.a]);
    const started = performance.now();
    const active = chart.wasm.wants_animation();
    chart.wasm.set_animation_time(started + 100);
    const middle_hit = chart.general_hit_test(0, center[0], center[1])?.series === radar.id;
    const during = chart.take_screenshot().toDataURL();
    chart.wasm.set_animation_time(started + 200);
    const end_hit = chart.general_hit_test(0, center[0], center[1])?.series === radar.id;
    const after = chart.take_screenshot().toDataURL();
    const idle = !chart.wasm.wants_animation();
    chart.remove();
    host.remove();
    return { start_hit, middle_hit, end_hit, active, idle, changed_mid: before !== during, changed_end: during !== after };
  });
  expect(result).toEqual({
    start_hit: true, middle_hit: true, end_hit: true,
    active: true, idle: true, changed_mid: true, changed_end: true,
  });
});

test("radar category entry keeps its first Canvas2D frame and center hit", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:400px;height:400px";
    document.body.appendChild(host);
    const chart = await create_chart(host, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "polar" } },
    });
    chart.resize(400, 400, 1);
    chart.add_axis({ id: "entry-angle", pane: 0, dimension: "angle", scale: "angular_category", visible: false });
    chart.add_axis({ id: "entry-radius", pane: 0, dimension: "radius", scale: "radial_linear", visible: false });
    const radar = chart.add_series("radar", { pane: 0, x_axis_id: "entry-angle", y_axis_id: "entry-radius" });
    const rows = [
      { id: "a", x: "A", y: 1 }, { id: "b", x: "B", y: 2 },
      { id: "c", x: "C", y: 4 }, { id: "d", x: "D", y: 12 },
    ];
    radar.set_data(rows.slice(0, 3));
    const geometry = chart.panes()[0].get_geometry();
    const center = [geometry.width / 2, geometry.top + geometry.height / 2];
    const pixels = (canvas) => canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data;
    const before_canvas = chart.take_screenshot();
    const before = before_canvas.toDataURL();
    chart.set_general_transition_duration(200);
    radar.set_data(rows);
    const started = performance.now();
    const active = chart.wasm.wants_animation();
    const initial_canvas = chart.take_screenshot();
    // The start frame carries the entering vertex, so Firefox's path AA can round an edge pixel
    // differently by 1/255 (measured: one pixel on the dark surface); Chromium matches exactly.
    const [before_pixels, initial_pixels] = [pixels(before_canvas), pixels(initial_canvas)];
    let start_diff_pixels = 0;
    let start_diff_max = 0;
    for (let i = 0; i < before_pixels.length; i += 4) {
      let delta = 0;
      for (let channel = 0; channel < 4; channel += 1) {
        delta = Math.max(delta, Math.abs(before_pixels[i + channel] - initial_pixels[i + channel]));
      }
      if (delta !== 0) start_diff_pixels += 1;
      start_diff_max = Math.max(start_diff_max, delta);
    }
    const same_start = start_diff_max <= 1 && start_diff_pixels <= 4;
    chart.wasm.set_animation_time(started + 100);
    const middle_hit = chart.general_hit_test(0, center[0], center[1])?.series === radar.id;
    const middle = chart.take_screenshot().toDataURL();
    chart.wasm.set_animation_time(started + 200);
    const final_hit = chart.general_hit_test(0, center[0], center[1])?.series === radar.id;
    const after = chart.take_screenshot().toDataURL();
    const idle = !chart.wasm.wants_animation();
    chart.remove();
    host.remove();
    return { active, idle, same_start, middle_hit, final_hit, changed_middle: before !== middle, changed_final: middle !== after };
  });
  expect(result).toEqual({
    active: true, idle: true, same_start: true,
    middle_hit: true, final_hit: true, changed_middle: true, changed_final: true,
  });
});

test("missing scatter Y enters and exits on the public browser clock", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:400px;height:300px";
    document.body.appendChild(host);
    const chart = await create_chart(host, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "continuous", scale: "linear" } },
    });
    chart.resize(400, 300, 1);
    chart.add_axis({ id: "missing-x", pane: 0, dimension: "x", scale: "linear", domain: [0, 10], visible: false });
    chart.add_axis({ id: "missing-y", pane: 0, dimension: "y", scale: "linear", domain: [0, 20], visible: false });
    const scatter = chart.add_series("scatter", { pane: 0, x_axis_id: "missing-x", y_axis_id: "missing-y" });
    const row = y => [{ id: "one", x: 5, y }];
    const geometry = chart.panes()[0].get_geometry();
    const hit_y = () => {
      const hits = [];
      for (let y = geometry.top; y < geometry.top + geometry.height; y += 2) {
        if (chart.general_hit_test(0, geometry.width / 2, y)?.series === scatter.id) hits.push(y);
      }
      return hits.length ? hits[Math.floor(hits.length / 2)] : null;
    };
    scatter.set_data(row(null));
    const before = hit_y();
    chart.set_general_transition_duration(200);
    scatter.set_data(row(12));
    const started = performance.now();
    const active = chart.wasm.wants_animation();
    const entry_start = hit_y();
    chart.wasm.set_animation_time(started + 100);
    const entry_middle = hit_y();
    chart.wasm.set_animation_time(started + 200);
    const entry_end = hit_y();
    scatter.set_data(row(null));
    const exit_start = hit_y();
    chart.wasm.set_animation_time(started + 300);
    const exit_middle = hit_y();
    chart.wasm.set_animation_time(started + 420);
    const exit_end = hit_y();
    const idle = !chart.wasm.wants_animation();
    chart.remove();
    host.remove();
    return { before, active, entry_start, entry_middle, entry_end, exit_start, exit_middle, exit_end, idle };
  });
  expect(result.before).toBeNull();
  expect(result.active).toBe(true);
  expect(result.entry_start).toBeNull();
  expect(result.entry_middle).toBeGreaterThan(result.entry_end + 30);
  expect(result.exit_start).toBe(result.entry_end);
  expect(result.exit_middle).toBeGreaterThan(result.exit_start + 30);
  expect(result.exit_end).toBeNull();
  expect(result.idle).toBe(true);
});

test("missing error bounds expand from their center in Canvas2D", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:400px;height:300px";
    document.body.appendChild(host);
    const chart = await create_chart(host, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "continuous", scale: "linear" } },
    });
    chart.resize(400, 300, 1);
    chart.add_axis({ id: "bounds-x", pane: 0, dimension: "x", scale: "linear", domain: [0, 20], visible: false });
    chart.add_axis({ id: "bounds-y", pane: 0, dimension: "y", scale: "linear", domain: [0, 20], visible: false });
    const bars = chart.add_series("error_bar", { pane: 0, x_axis_id: "bounds-x", y_axis_id: "bounds-y" });
    const row = valid => [{
      id: "one", x: 5, y: 10,
      x_low: valid ? 4 : null, x_high: valid ? 6 : null,
      y_low: valid ? 8 : null, y_high: valid ? 12 : null,
    }];
    bars.set_data(row(false));
    const before = chart.take_screenshot().toDataURL();
    chart.set_general_transition_duration(200);
    bars.set_data(row(true));
    const started = performance.now();
    const active = chart.wasm.wants_animation();
    const initial = chart.take_screenshot().toDataURL();
    chart.wasm.set_animation_time(started + 100);
    const middle = chart.take_screenshot().toDataURL();
    chart.wasm.set_animation_time(started + 200);
    const after = chart.take_screenshot().toDataURL();
    const idle = !chart.wasm.wants_animation();
    chart.remove();
    host.remove();
    return { active, idle, same_start: before === initial, changed_middle: before !== middle, changed_end: middle !== after };
  });
  expect(result).toEqual({ active: true, idle: true, same_start: true, changed_middle: true, changed_end: true });
});

test("temporal X transition moves the public hit target through the browser clock", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:400px;height:300px";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(400, 300, 1);
    const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "temporal" } });
    const epoch = 1_700_000_000_000;
    chart.add_axis({ id: "motion-x", pane: pane.pane_index(), dimension: "x", scale: "temporal", domain: [epoch, epoch + 4_000], visible: false });
    chart.add_axis({ id: "motion-y", pane: pane.pane_index(), dimension: "y", scale: "linear", domain: [0, 10], visible: false });
    const line = chart.add_series("xy_line", {
      pane: pane.pane_index(), x_axis_id: "motion-x", y_axis_id: "motion-y", point_markers: true,
    });
    line.set_data([{ id: "moving", x: epoch + 1_000, y: 5 }]);
    const geometry = pane.get_geometry();
    const y = geometry.top + geometry.height / 2;
    const hit_x = () => {
      const hits = [];
      for (let x = 0; x < geometry.width; x += 2) {
        if (chart.general_hit_test(pane.pane_index(), x, y)?.series === line.id) hits.push(x);
      }
      return hits.length ? hits[Math.floor(hits.length / 2)] : null;
    };
    const start = hit_x();
    const start_image = chart.take_screenshot().toDataURL();
    chart.set_general_transition_duration(200);
    line.set_data([{ id: "moving", x: epoch + 3_000, y: 5 }]);
    const started = performance.now();
    const active = chart.wasm.wants_animation();
    const initial = hit_x();
    chart.wasm.set_animation_time(started + 100);
    const middle = hit_x();
    const middle_image = chart.take_screenshot().toDataURL();
    chart.wasm.set_animation_time(started + 200);
    const end = hit_x();
    const end_image = chart.take_screenshot().toDataURL();
    const idle = !chart.wasm.wants_animation();
    chart.remove();
    host.remove();
    return {
      start, initial, middle, end, active, idle, width: geometry.width,
      start_to_middle_pixels_changed: start_image !== middle_image,
      middle_to_end_pixels_changed: middle_image !== end_image,
    };
  });
  expect(result.active).toBe(true);
  expect(result.idle).toBe(true);
  expect(result.start).not.toBeNull();
  expect(Math.abs(result.initial - result.start)).toBeLessThanOrEqual(2);
  expect(result.middle).toBeGreaterThan(result.start + result.width * 0.15);
  expect(result.middle).toBeLessThan(result.end - result.width * 0.15);
  expect(result.start_to_middle_pixels_changed).toBe(true);
  expect(result.middle_to_end_pixels_changed).toBe(true);
});

test("category reorder moves column hits and Canvas2D pixels with the axis clock", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:400px;height:300px";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(400, 300, 1);
    const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "category", scale: "band" } });
    chart.add_axis({ id: "motion-x", pane: pane.pane_index(), dimension: "x", scale: "band" });
    chart.add_axis({ id: "motion-y", pane: pane.pane_index(), dimension: "y", scale: "linear", domain: [0, 10], visible: false });
    const bars = chart.add_series("column", { pane: pane.pane_index(), x_axis_id: "motion-x", y_axis_id: "motion-y" });
    const rows = {
      a: { id: "a", x: "A", y: 2 }, b: { id: "b", x: "B", y: 4 }, c: { id: "c", x: "C", y: 6 },
    };
    bars.set_data([rows.a, rows.b, rows.c]);
    const geometry = pane.get_geometry();
    let hit_y = null;
    for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2 && hit_y === null; y += 2) {
      for (let x = 0; x < geometry.width; x += 4) {
        if (chart.general_hit_test(pane.pane_index(), x, y)?.row_id === "a") {
          hit_y = y;
          break;
        }
      }
    }
    const hit_x = () => {
      const hits = [];
      for (let x = 0; x < geometry.width; x += 2) {
        if (chart.general_hit_test(pane.pane_index(), x, hit_y)?.row_id === "a") hits.push(x);
      }
      return hits.length ? hits[Math.floor(hits.length / 2)] : null;
    };
    const start = hit_x();
    const start_image = chart.take_screenshot().toDataURL();
    chart.set_general_transition_duration(200);
    bars.set_data([rows.c, rows.a, rows.b]);
    const started = performance.now();
    const active = chart.wasm.wants_animation();
    const initial = hit_x();
    chart.wasm.set_animation_time(started + 100);
    const middle = hit_x();
    const middle_image = chart.take_screenshot().toDataURL();
    chart.wasm.set_animation_time(started + 200);
    const end = hit_x();
    const end_image = chart.take_screenshot().toDataURL();
    const idle = !chart.wasm.wants_animation();
    chart.remove();
    host.remove();
    return {
      hit_y, start, initial, middle, end, active, idle,
      start_to_middle_pixels_changed: start_image !== middle_image,
      middle_to_end_pixels_changed: middle_image !== end_image,
    };
  });
  expect(result.active).toBe(true);
  expect(result.idle).toBe(true);
  expect(result.hit_y).not.toBeNull();
  expect(result.start).not.toBeNull();
  expect(Math.abs(result.initial - result.start)).toBeLessThanOrEqual(2);
  expect(result.middle).toBeGreaterThan(result.start + 10);
  expect(result.middle).toBeLessThan(result.end - 10);
  expect(result.start_to_middle_pixels_changed).toBe(true);
  expect(result.middle_to_end_pixels_changed).toBe(true);
});

test("matched category row moves across fixed slots in hits and Canvas2D pixels", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:400px;height:300px";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(400, 300, 1);
    const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "category", scale: "band" } });
    chart.add_axis({ id: "motion-x", pane: pane.pane_index(), dimension: "x", scale: "band", domain: ["A", "B", "C"] });
    chart.add_axis({ id: "motion-y", pane: pane.pane_index(), dimension: "y", scale: "linear", domain: [0, 10], visible: false });
    const bars = chart.add_series("column", { pane: pane.pane_index(), x_axis_id: "motion-x", y_axis_id: "motion-y" });
    const row = (x) => [{ id: "moving", x, y: 5 }];
    bars.set_data(row("A"));
    const geometry = pane.get_geometry();
    let hit_y = null;
    for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2 && hit_y === null; y += 2) {
      for (let x = 0; x < geometry.width; x += 4) {
        if (chart.general_hit_test(pane.pane_index(), x, y)?.row_id === "moving") {
          hit_y = y;
          break;
        }
      }
    }
    const hit_x = () => {
      const hits = [];
      for (let x = 0; x < geometry.width; x += 2) {
        if (chart.general_hit_test(pane.pane_index(), x, hit_y)?.row_id === "moving") hits.push(x);
      }
      return hits.length ? hits[Math.floor(hits.length / 2)] : null;
    };
    const start = hit_x();
    const start_image = chart.take_screenshot().toDataURL();
    chart.set_general_transition_duration(200);
    bars.set_data(row("C"));
    const started = performance.now();
    const active = chart.wasm.wants_animation();
    const initial = hit_x();
    chart.wasm.set_animation_time(started + 100);
    const middle = hit_x();
    const middle_image = chart.take_screenshot().toDataURL();
    chart.wasm.set_animation_time(started + 200);
    const end = hit_x();
    const end_image = chart.take_screenshot().toDataURL();
    const idle = !chart.wasm.wants_animation();
    chart.remove();
    host.remove();
    return {
      hit_y, start, initial, middle, end, active, idle,
      start_to_middle_pixels_changed: start_image !== middle_image,
      middle_to_end_pixels_changed: middle_image !== end_image,
    };
  });
  expect(result.active).toBe(true);
  expect(result.idle).toBe(true);
  expect(result.hit_y).not.toBeNull();
  expect(result.start).not.toBeNull();
  expect(Math.abs(result.initial - result.start)).toBeLessThanOrEqual(2);
  expect(result.middle).toBeGreaterThan(result.start + 20);
  expect(result.middle).toBeLessThan(result.end - 20);
  expect(Math.abs(result.middle - (result.start + result.end) / 2)).toBeLessThan(8);
  expect(result.start_to_middle_pixels_changed).toBe(true);
  expect(result.middle_to_end_pixels_changed).toBe(true);
});

test("default legend follows programmatic series changes and localized action labels", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.evaluate(async () => {
    const { create_chart, create_general_legend } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:480px;height:300px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "category", scale: "band" } },
    });
    chart.resize(480, 300, 1);
    chart.add_axis({ id: "x", pane: 0, dimension: "x", scale: "band" });
    chart.add_axis({ id: "y", pane: 0, dimension: "y", scale: "linear" });
    const series = chart.add_series("column", { pane: 0, x_axis_id: "x", y_axis_id: "y", title: "Revenue" });
    series.set_data([{ x: "A", y: 1 }]);
    const legend = create_general_legend(chart, host, {
      lang: "fr-FR", label: "Légende", format_action: (visible, title) => `${visible ? "Masquer" : "Afficher"} ${title}`,
    });
    window.__legendProgrammatic = { chart, host, series, legend };
  });
  const legend = page.getByRole("group", { name: "Légende" });
  await expect(legend).toHaveAttribute("lang", "fr-FR");
  await expect(legend.getByRole("button", { name: "Masquer Revenue" })).toHaveAttribute("aria-pressed", "true");
  await page.evaluate(() => window.__legendProgrammatic.series.set_visible(false));
  await expect(legend.getByRole("button", { name: "Afficher Revenue" })).toHaveAttribute("aria-pressed", "false");
  await page.evaluate(() => window.__legendProgrammatic.series.apply_options({ title: "Bookings", visible: true }));
  await expect(legend.getByRole("button", { name: "Masquer Bookings" })).toHaveAttribute("aria-pressed", "true");
  await page.evaluate(() => {
    const fixture = window.__legendProgrammatic;
    fixture.legend.detach(); fixture.chart.remove(); fixture.host.remove();
    delete window.__legendProgrammatic;
  });
});

test("default general tooltip follows public engine hits and detaches cleanly", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const point = await page.evaluate(async () => {
    const { create_chart, create_general_tooltip } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:480px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "category", scale: "band" } },
    });
    chart.resize(720, 480, 1);
    const pane = chart.panes()[0];
    chart.add_axis({ id: "x", pane: 0, dimension: "x", scale: "band" });
    chart.add_axis({ id: "y", pane: 0, dimension: "y", scale: "linear" });
    const first = chart.add_series("column", { pane: 0, x_axis_id: "x", y_axis_id: "y", title: "Revenue" });
    const second = chart.add_series("column", { pane: 0, x_axis_id: "x", y_axis_id: "y", title: "Margin" });
    first.set_data([{ x: "A", y: 42 }, { x: "B", y: 55 }]);
    second.set_data([{ x: "A", y: 21 }, { x: "B", y: 28 }]);
    chart.render();
    const tooltip = create_general_tooltip(chart, host);
    window.__generalTooltipFixture = { chart, host, tooltip };
    const geometry = pane.get_geometry();
    for (let y = Math.ceil(geometry.top); y < geometry.top + geometry.height; y += 5) {
      for (let x = 0; x < geometry.width; x += 5) {
        const hit = chart.general_hit_test(0, x, y);
        if (hit?.series === first.id && hit.row === 0) return { x: x + geometry.left, y };
      }
    }
    throw new Error("the first public column has no exact hit");
  });
  await page.mouse.move(point.x, point.y);
  const tooltip = page.getByRole("tooltip");
  await expect(tooltip).toBeVisible();
  await expect(tooltip).toContainText("Revenue: 42");
  await expect(tooltip).toContainText("Margin: 21");
  await page.evaluate(async () => {
    const { create_general_tooltip } = await import("/dist/aeris_charts_financial.js");
    const fixture = window.__generalTooltipFixture;
    fixture.tooltip.detach();
    fixture.tooltip = create_general_tooltip(fixture.chart, fixture.host, {
      lang: "fr-FR", format_detail: (item) => `${item.value} unités`,
    });
  });
  await page.mouse.move(point.x + 2, point.y + 2);
  await page.mouse.move(point.x, point.y);
  await expect(tooltip).toHaveAttribute("lang", "fr-FR");
  await expect(tooltip).toContainText("42 unités");
  await expect(tooltip).toHaveCSS("overflow-wrap", "anywhere");
  await page.mouse.move(750, 500);
  await expect(tooltip).toBeHidden();
  await page.evaluate(() => {
    const fixture = window.__generalTooltipFixture;
    fixture.tooltip.detach();
    fixture.chart.remove();
    fixture.host.remove();
  });
  await expect(tooltip).toHaveCount(0);
});

test("general dashboard keeps rendering when WebGPU has no adapter and does not retry on each card", async ({ page, browserName }) => {
  test.skip(browserName !== "chromium", "WebGPU adapter interception is Chromium-specific");
  const fallback_warnings = [];
  const page_errors = [];
  page.on("console", (message) => {
    if (message.type() === "warning" && message.text().startsWith("aeris_charts: WebGPU fallback")) {
      fallback_warnings.push(message.text());
    }
  });
  page.on("pageerror", (error) => page_errors.push(error.message));
  await page.addInitScript(() => {
    window.__adapter_requests = 0;
    const gpu = navigator.gpu;
    if (gpu) {
      Object.defineProperty(gpu, "requestAdapter", {
        configurable: true,
        value: async () => {
          window.__adapter_requests += 1;
          return null;
        },
      });
    }
  });
  await page.goto("/?demo=general&theme=dark");
  await page.waitForFunction(() => window.__generalDashboard?.ready === true);
  await expect(page.locator("#general_workspace .general-chart-card").first()).toHaveAttribute("data-mounted", "true");

  const before = await page.evaluate(() => ({
    requests: window.__adapter_requests,
    errors: window.__generalDashboard.errors,
    active: window.__generalDashboard.active_summary(),
    badge: document.getElementById("general_runtime_badge")?.textContent,
  }));
  expect(before.requests).toBe(2); // HighPerformance + default, once for the entire page.
  expect(before.errors).toEqual([]);
  expect(before.active.length).toBeGreaterThan(0);
  expect(before.active.every(({ backend, backend_status }) =>
    backend === "canvas2d" && backend_status.reason === "adapter_unavailable")).toBe(true);
  expect(before.badge).toContain("WebGPU fallback (adapter_unavailable)");

  // Scroll well down into the standard-build cards without entering the IntersectionObserver
  // pre-mount margin of the trailing complete-only cards (which instantiate a separate WASM build).
  const target = page.locator("#general_workspace .general-chart-card:not([data-complete-only=\"true\"])").nth(45);
  await target.scrollIntoViewIfNeeded();
  await expect(target).toHaveAttribute("data-mounted", "true");
  expect(await page.evaluate(() => window.__adapter_requests)).toBe(before.requests);
  expect(fallback_warnings).toHaveLength(1);
  expect(page_errors).toEqual([]);
});

test("React adapter keeps chart and series identities across rerenders and disposes under StrictMode", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactAdapter();
  });
  expect(result).toEqual({
    same_chart: true,
    same_financial_handle: true,
    same_general_handle: true,
    same_forecast_handle: true,
    same_financial_id: true,
    same_general_id: true,
    updated_general_title: "Updated revenue",
    updated_general_color: "#dc2626",
    updated_general_axis: "revenue-alt",
    updated_general_order: true,
    updated_axis_title: "Updated revenue axis",
    pane_index_stable: true,
    pane_count: 2,
    axis_count: 3,
    general_legend_count: 2,
    child_cleanup: true,
    general_pane_stale: true,
    disposed: true,
  });
});

test("React general declarations map records once per changed input and retain engine handles", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactDeclarations();
  });
  expect(result).toEqual({
    same_chart: true,
    same_series: true,
    initial_calls: 2,
    retained_calls: 2,
    changed_calls: 4,
    axis_count: 2,
    data_value: 27,
  });
});

test("public pane composition is atomic, retains compatible identities, and replaces only a renamed key", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "width:640px;height:320px";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false, accessibility: false });
    const earlier = chart.addPane({
      preserve_empty: true,
      horizontal_domain: { type: "category", scale: "band" },
    });
    const pane = chart.addPane({
      preserve_empty: true,
      horizontal_domain: { type: "category", scale: "band" },
    });
    const before_remove = pane.paneIndex();
    const axes = [
      { id: "month", dimension: "x", position: "bottom", scale: "band" },
      { id: "value", dimension: "y", position: "left", scale: "linear" },
    ];
    const first = chart.compose_general_pane({
      pane,
      axes,
      series: [{
        key: "actual",
        kind: "xy_line",
        options: { x_axis_id: "month", y_axis_id: "value", title: "Actual" },
        data: [{ id: "jan", x: "Jan", y: 12 }],
      }, {
        key: "forecast",
        kind: "xy_line",
        options: { x_axis_id: "month", y_axis_id: "value", title: "Forecast" },
        data: [{ id: "jan-f", x: "Jan", y: 15 }],
      }],
      references: [{
        key: "target",
        options: { kind: "line", axis_id: "value", value: 20 },
      }],
    });
    const actual = first.series[0].handle;
    const forecast = first.series[1].handle;
    const target = first.references[0].handle;
    const second = chart.compose_general_pane({
      pane,
      axes: [
        axes[0],
        { ...axes[1], title: "Updated value" },
      ],
      series: [{
        key: "forecast",
        current: forecast,
        kind: "xy_line",
        options: { x_axis_id: "month", y_axis_id: "value", title: "Updated forecast" },
        data: [{ id: "jan-f", x: "Jan", y: 31 }],
      }, {
        key: "actual",
        current: actual,
        kind: "xy_line",
        options: { x_axis_id: "month", y_axis_id: "value", title: "Updated actual", visible: false },
        data: [{ id: "jan", x: "Jan", y: 27 }],
      }],
      references: [{
        key: "target",
        current: target,
        options: { kind: "line", axis_id: "value", value: 25 },
      }],
    });
    const updated_forecast = second.series[0].handle;
    const updated_actual = second.series[1].handle;
    const updated_target = second.references[0].handle;
    const retained = {
      same_actual: updated_actual === actual,
      same_forecast: updated_forecast === forecast,
      same_target: updated_target.id === target.id,
      actual_value: actual.dataAt(0)?.value,
      forecast_value: forecast.dataAt(0)?.value,
      actual_visible: actual.options().visible,
      order: chart.general_series_order(before_remove).map((series) => series.id),
      expected_order: [forecast.id, actual.id],
    };
    let failure = "";
    try {
      chart.compose_general_pane({
        pane,
        axes: [
          axes[0],
          { id: "value", dimension: "y", position: "left", scale: "log" },
          { id: "leaked", dimension: "y", position: "right", scale: "linear" },
        ],
        series: [{
          key: "forecast",
          current: updated_forecast,
          kind: "xy_line",
          options: { x_axis_id: "month", y_axis_id: "value", title: "Invalid" },
          data: [{ id: "jan-f", x: "Jan", y: -31 }],
        }, {
          key: "forecast",
          kind: "column",
          options: { x_axis_id: "month", y_axis_id: "leaked" },
          data: [{ id: "jan-leaked", x: "Jan", y: 1 }],
        }],
        references: [{
          key: "leaked-reference",
          options: { kind: "line", axis_id: "leaked", value: 1 },
        }],
      });
    } catch (error) {
      failure = error.message;
    }
    const after_failure = {
      same_order: chart.general_series_order(before_remove)[0] === forecast
        && chart.general_series_order(before_remove)[1] === actual,
      axes: chart.axes(before_remove).map((axis) => axis.options().id),
      series_count: chart.general_series_order(before_remove).length,
      reference_count: chart.general_references(before_remove).length,
      leaked_axis: chart.axis("leaked") !== null,
      actual_title: actual.options().title,
      target_value: target.options().value,
    };
    const third = chart.compose_general_pane({
      pane,
      axes: second.axes.map((axis) => axis.options()),
      series: [{
        key: "forecast-renamed",
        current: updated_forecast,
        kind: "xy_line",
        options: { x_axis_id: "month", y_axis_id: "value", title: "Renamed forecast" },
        data: [{ id: "jan-f", x: "Jan", y: 32 }],
      }, {
        key: "actual",
        current: updated_actual,
        kind: "xy_line",
        options: { x_axis_id: "month", y_axis_id: "value", title: "Updated actual", visible: true },
        data: [{ id: "jan", x: "Jan", y: 28 }],
      }],
      references: [{
        key: "target",
        current: updated_target,
        options: { kind: "line", axis_id: "value", value: 26 },
      }],
    });
    const renamed = third.series[0].handle;
    let old_forecast_stale = false;
    try {
      forecast.options();
    } catch (error) {
      old_forecast_stale = error.code === "stale_handle";
    }
    const replacement = {
      renamed_replaced: renamed !== forecast,
      exact_next_id: renamed.id === Math.max(actual.id, forecast.id) + 1,
      old_forecast_stale,
      actual_retained: third.series[1].handle === actual,
      actual_live_value: actual.dataAt(0)?.value,
      series_count: chart.general_series_order(before_remove).length,
      reference_retained: third.references[0].handle.id === target.id,
    };
    chart.remove_pane(earlier.paneIndex());
    const after_remove = pane.paneIndex();
    const rebound = chart.compose_general_pane({
      pane,
      axes: third.axes.map((axis) => axis.options()),
      series: [{
        key: "forecast-renamed",
        current: renamed,
        kind: "xy_line",
        options: { x_axis_id: "month", y_axis_id: "value", title: "Renamed forecast" },
        data: [{ id: "jan-f", x: "Jan", y: 33 }],
      }, {
        key: "actual",
        current: actual,
        kind: "xy_line",
        options: { x_axis_id: "month", y_axis_id: "value", title: "Updated actual", visible: true },
        data: [{ id: "jan", x: "Jan", y: 29 }],
      }],
      references: [{
        key: "target",
        current: third.references[0].handle,
        options: { kind: "line", axis_id: "value", value: 27 },
      }],
    });
    const pane_binding = {
      before_remove,
      after_remove,
      axis_count: chart.axes(after_remove).length,
      same_renamed: rebound.series[0].handle === renamed,
      same_actual: rebound.series[1].handle === actual,
      renamed_value: renamed.dataAt(0)?.value,
      actual_value: actual.dataAt(0)?.value,
    };
    chart.remove();
    host.remove();
    return {
      pane_binding,
      failure,
      after_failure,
      retained,
      replacement,
    };
  });
  expect(result.failure).toContain("composition keys must be bounded, nonempty, and unique");
  expect(result).toMatchObject({
    pane_binding: {
      before_remove: 2,
      after_remove: 1,
      axis_count: 2,
      same_renamed: true,
      same_actual: true,
      renamed_value: 33,
      actual_value: 29,
    },
    after_failure: {
      same_order: true,
      axes: ["month", "value"],
      series_count: 2,
      reference_count: 1,
      leaked_axis: false,
      actual_title: "Updated actual",
      target_value: 25,
    },
    retained: {
      same_actual: true,
      same_forecast: true,
      same_target: true,
      actual_value: 27,
      forecast_value: 31,
      actual_visible: false,
    },
    replacement: {
      renamed_replaced: true,
      exact_next_id: true,
      old_forecast_stale: true,
      actual_retained: true,
      actual_live_value: 28,
      series_count: 2,
      reference_retained: true,
    },
  });
  expect(result.retained.order).toEqual(result.retained.expected_order);
});

test("React GeneralPane composes a multi-change commit once and skips ten equivalent idle rerenders", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactCompositionTransactions();
  });
  expect(result.multi_change).toMatchObject({
    calls: { compose: 1, validate: 0, direct_add: 0, direct_remove: 0, direct_reorder: 0 },
    map_calls: 2,
    same_sales: true,
    same_forecast: true,
    same_mapped: true,
    axis_title: "Updated sales",
  });
  expect(result.multi_change.order).toEqual(result.multi_change.expected_order);
  expect(result.idle).toEqual({
    calls: { compose: 0, validate: 0, direct_add: 0, direct_remove: 0, direct_reorder: 0 },
    map_calls: 0,
  });
});

test("React general-only composition owns the first pane through Strict Mode and remount", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactGeneralFirstPane();
  });
  expect(result).toEqual({
    initial: { pane_count: 1, pane_index: 0, series_count: 1, all_series_count: 1 },
    empty: { pane_count: 1, same_pane: true },
    remounted: { pane_count: 1, pane_index: 0, value: 12 },
  });
});

test("React general-only autoSize follows resize and hidden-container reveal", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactResponsiveGeneralFirstPane();
  });
  expect(result.initial).toEqual([700, 350]);
  expect(result.resized).toEqual([420, 210]);
  expect(result.hidden).toEqual({ width: 0, size: [420, 210] });
  expect(result.revealed).toEqual([480, 260]);
  expect(result.panes).toBe(1);
  expect(result.active).toBe(true);
  expect(result.same_series).toBe(true);
  expect(["jan", "feb"]).toContain(result.hit);
});

test("React GeneralPane rejects unsupported child declarations without installing resources", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactUnsupportedChild();
  });
  expect(result).toEqual({
    failure: "GeneralPane received an unsupported child declaration",
    pane_count: 1,
    axis_count: 0,
    series_count: 0,
  });
});

test("React references and default controls follow the retained general pane", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactComponents();
  });
  expect(result).toMatchObject({
    same_chart: true,
    same_series: true,
    same_reference: true,
    reference_count: 1,
    reference_value: 16,
    toggled: true,
    labels: true,
    brush: { type: "category", from: "Jan", to: "Feb" },
    tooltip_count: 1,
  });
});

test("React brush accepts semantic controlled values and reports uncontrolled changes", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactControlledBrush();
  });
  expect(result).toEqual({
    first: { type: "category", from: "Feb", to: "Feb" },
    callback: { type: "category", from: "Jan", to: "Feb" },
    held: { type: "category", from: "Feb", to: "Feb" },
    updated: { type: "category", from: "Jan", to: "Feb" },
    uncontrolled: null,
    change_count: 2,
  });
});

test("React chart readiness failure disposes its chart and permits a clean retry", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactChartReadyFailure();
  });
  expect(result).toEqual({
    failure: "expected chart readiness failure",
    stale: true,
    retry_live: true,
  });
});

test("React financial readiness failure does not strand its series", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactFinancialFailure();
  });
  expect(result.failure).toBe("expected financial readiness failure");
  expect(result).toMatchObject({ after_failure: 0, after_retry: 1, retry_live: true });
});

test("React hydrates its empty server host and commits the latest concurrent render", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactHydration();
  });
  expect(result).toEqual({
    server_has_canvas: false,
    same_chart: true,
    same_series: true,
    value: 27,
    errors: [],
  });
});

test("React rejects an invalid structural axis render before changing live handles", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactAxisPreflight();
  });
  expect(result.error).toContain("incompatible with the pane domain");
  expect(result.validation_count).toBe(1);
  expect(result).toMatchObject({
    after_invalid: {
      same_axis: true,
      same_series: true,
      axis_scale: "band",
      series_title: "Sales",
      pane_count: 2,
    },
    recovered: true,
  });
});

test("React rejects an invalid reference render before changing series or reference state", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactReferencePreflight();
  });
  expect(result.error).toContain("numeric reference values must be finite numbers");
  expect(result.validation_count).toBe(1);
  expect(result).toMatchObject({
    after_invalid: { series_title: "Sales", reference_value: 14, reference_count: 1 },
    same_series: true,
    same_reference: true,
  });
});

test("React rejects invalid data on a kind change before removing the prior series", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactSeriesPreflight();
  });
  expect(result.row_error).toContain("range_bar rows require low and high fields");
  expect(result.axis_error).toContain("scatter/bubble requires a continuous pane");
  // One delivery for each of the two rejected commits.
  expect(result.validation_count).toBe(2);
  expect(result).toMatchObject({
    retained: { same_series: true, kind: "column", value: 12 },
    after_axis_error: { same_series: true, kind: "column", value: 12 },
    recovered: true,
    valid_transition: { replaced: true, old_stale: true, new_kind: "range_bar", new_value: 15 },
  });
});

test("React validates a reference against a proposed structural axis before replacement", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactReferenceAxisPreflight();
  });
  expect(result.error).toContain("general reference values on logarithmic axes must be positive");
  expect(result.validation_count).toBe(1);
  expect(result).toMatchObject({
    retained: { same_series: true, same_reference: true, axis_scale: "linear" },
    applied: { axis_scale: "log", reference_value: 20, series_replaced: true },
  });
});

test("React rejects scatter data incompatible with a proposed logarithmic axis", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactLogDataPreflight();
  });
  expect(result.error).toContain("logarithmic general-series Y values must be positive");
  expect(result.imperative_error).toBe(result.error);
  expect(result.validation_count).toBe(1);
  expect(result).toMatchObject({
    retained: { same_series: true, axis_scale: "linear", value: -5 },
    applied: { axis_scale: "log", value: 5 },
  });
});

test("React general-series installation rolls back rejected initial data", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactFailureCleanup();
  });
  expect(result.failure).toContain("category X values must be strings");
  expect(result).toMatchObject({ pane_count: 1, axis_count: 0, legend_count: 0 });
});

test("React readiness callback failure cleans up and permits a valid retry", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactCallbackFailureCleanup();
  });
  expect(result).toEqual({
    failure: "expected readiness callback failure",
    after_failure: { pane_count: 1, axis_count: 0, legend_count: 0 },
    after_retry: { pane_count: 2, axis_count: 3, legend_count: 1 },
    disposed: true,
  });
});

test("React GeneralPane retains every handle across presentation, data, axis, reference, and label edits", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactRetainedIdentities();
  });
  expect(result.initial.series_ids).toHaveLength(2);
  expect(result.initial.reference_ids).toHaveLength(1);
  expect(result.initial.series_ready).toBeGreaterThanOrEqual(2);
  expect(result.initial.reference_ready).toBeGreaterThanOrEqual(1);
  const retained = {
    series_ids: result.initial.series_ids,
    reference_ids: result.initial.reference_ids,
    same_handles: true,
    axes_live: true,
    series_ready: result.initial.series_ready,
    reference_ready: result.initial.reference_ready,
  };
  const unchanged_axis = { title: "Sales axis", position: "left", tick_count: 5, grid_visible: true };
  const changed_axis = { title: "Revenue axis", position: "right", tick_count: 3, grid_visible: false };
  expect(result.steps.series_title_color).toEqual({
    ...retained, title: "Revenue", color: "#dc2626", visible: true, values: [12, 19],
    axis: unchanged_axis, reference: { value: 14, color: "#f59e0b" }, labels: false,
  });
  expect(result.steps.series_visibility).toEqual({
    ...retained, title: "Revenue", color: "#dc2626", visible: false, values: [12, 19],
    axis: unchanged_axis, reference: { value: 14, color: "#f59e0b" }, labels: false,
  });
  expect(result.steps.data_replacement).toEqual({
    ...retained, title: "Revenue", color: "#dc2626", visible: false, values: [33, 44],
    axis: unchanged_axis, reference: { value: 14, color: "#f59e0b" }, labels: false,
  });
  expect(result.steps.axis_presentation).toEqual({
    ...retained, title: "Revenue", color: "#dc2626", visible: false, values: [33, 44],
    axis: changed_axis, reference: { value: 14, color: "#f59e0b" }, labels: false,
  });
  expect(result.steps.reference_options).toEqual({
    ...retained, title: "Revenue", color: "#dc2626", visible: false, values: [33, 44],
    axis: changed_axis, reference: { value: 18, color: "#10b981" }, labels: false,
  });
  expect(result.steps.labels_on).toEqual({
    ...retained, title: "Revenue", color: "#dc2626", visible: false, values: [33, 44],
    axis: changed_axis, reference: { value: 18, color: "#10b981" }, labels: true,
  });
  expect(result.steps.labels_off).toEqual({
    ...retained, title: "Revenue", color: "#dc2626", visible: false, values: [33, 44],
    axis: changed_axis, reference: { value: 18, color: "#10b981" }, labels: false,
  });
});

test("React rejects a reference bound to a removed or missing axis without changing the pane", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactReferenceAxisRemoval();
  });
  expect(result.before.axes.map((axis) => axis.id)).toEqual(["month", "sales", "alt"]);
  expect(result.before.series.map((series) => series.options.title)).toEqual(["Sales", "Trend"]);
  expect(result.before.references).toHaveLength(2);
  expect(result.after_removed).toEqual({ state: result.before, errors: 1 });
  expect(result.after_missing).toEqual({ state: result.before, errors: 2 });
  expect(result.errors[0]).toContain('general reference axis "alt" does not exist');
  expect(result.errors[1]).toContain('general reference axis "missing" does not exist');
  expect(result.errors).toHaveLength(2);
  expect(result).toMatchObject({
    recovered_title: "Recovered",
    recovered_ids: result.before.series.map((series) => series.id),
    recovered_reference_ids: result.before.references.map((reference) => reference.id),
    series_ready: 2,
    reference_ready: 2,
  });
});

test("React rejects invalid new or replacement series rows together with every valid change", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactInvalidSeriesBatch();
  });
  expect(result.before.series).toHaveLength(1);
  expect(result.before.series[0].options.title).toBe("Sales");
  expect(result.new_invalid_series).toEqual({ state: result.before, errors: 1, series_count: 1 });
  expect(result.invalid_replacement).toEqual({ state: result.before, errors: 2 });
  expect(result.errors).toHaveLength(2);
  for (const error of result.errors) expect(error).toContain("category X values must be strings");
  expect(result.recovered).toEqual({
    same_id: true, title: "Recovered", rows: [30], series_ready: 1, errors: 2,
  });
});

test("React mapper failure keeps the prior pane and ready-callback failures keep the complete new pane", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactCallbackFailures();
  });
  expect(result.mapper_failure).toEqual({
    errors: ["expected mapper failure"],
    keys: ["sales", "mapped"],
    sales_title: "Sales",
    mapped_values: [12, 19],
    reference_values: [14],
    axis_count: 2,
    series_ready: ["sales", "mapped"],
    reference_ready: ["target"],
    state_unchanged: true,
  });
  expect(result.series_ready_failure).toEqual({
    errors: ["expected mapper failure", "expected series ready failure"],
    keys: ["sales", "extra", "mapped"],
    sales_title: "Series ready title",
    mapped_values: [12, 19],
    reference_values: [14],
    axis_count: 2,
    series_ready: ["sales", "mapped", "extra"],
    reference_ready: ["target"],
  });
  expect(result.reference_ready_failure).toEqual({
    errors: ["expected mapper failure", "expected series ready failure", "expected reference ready failure"],
    keys: ["sales", "extra", "mapped"],
    sales_title: "Reference ready title",
    mapped_values: [12, 19],
    reference_values: [14, 2],
    axis_count: 2,
    series_ready: ["sales", "mapped", "extra"],
    reference_ready: ["target", "floor"],
  });
  expect(result.recovered).toEqual({
    errors: ["expected mapper failure", "expected series ready failure", "expected reference ready failure"],
    keys: ["sales", "extra", "mapped"],
    sales_title: "Recovered",
    mapped_values: [22, 29],
    reference_values: [14, 2],
    axis_count: 2,
    series_ready: ["sales", "mapped", "extra"],
    reference_ready: ["target", "floor"],
  });
  // Both new handles receive their callback; the two failures are delivered once, together.
  expect(result.multiple_ready_failures).toEqual({
    errors: [
      "expected mapper failure",
      "expected series ready failure",
      "expected reference ready failure",
      "general pane ready callbacks failed",
    ],
    keys: ["sales", "extra", "burst_a", "burst_b", "mapped"],
    sales_title: "Recovered",
    mapped_values: [22, 29],
    reference_values: [14, 2],
    axis_count: 2,
    series_ready: ["sales", "mapped", "extra", "burst_a", "burst_b"],
    reference_ready: ["target", "floor"],
  });
});

test("React delivers composition failures once to onValidationError or else to the nearest boundary", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactFailureDelivery();
  });
  const financial = { chart_live: true, financial_retained: true, financial_closes: [2, 4] };
  expect(result.validation_messages).toHaveLength(2);
  expect(result.validation_messages[0]).toContain("category X values must be strings");
  expect(result.validation_messages[1]).toBe("expected mapper failure");
  expect(result.handled_engine).toEqual({ validation: 1, boundary: 0, pane_count: 2, ...financial });
  expect(result.handled_mapper).toEqual({ validation: 2, boundary: 0, pane_count: 2, ...financial });
  expect(result.remounted_panes).toBe(2);
  expect(result.unhandled_engine.validation).toBe(2);
  expect(result.unhandled_engine.boundary).toHaveLength(1);
  expect(result.unhandled_engine.boundary[0]).toContain("category X values must be strings");
  expect(result.unhandled_engine).toMatchObject({ pane_count: 1, ...financial });
  expect(result.unhandled_mapper.validation).toBe(2);
  expect(result.unhandled_mapper.boundary).toHaveLength(2);
  expect(result.unhandled_mapper.boundary[1]).toBe("expected mapper failure");
  expect(result.unhandled_mapper).toMatchObject({ pane_count: 1, ...financial });
});

test("React legend and tooltip keep their DOM across new inline formatters and show the latest output", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const mounted = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.mountReactFormatterFixture();
  });
  expect(mounted.legend_text).toEqual(["T0:Margin", "T0:Sales"]);
  const retained = {
    same_legend: true, legend_connected: true, legend_count: 1,
    same_tooltip: true, tooltip_connected: true, tooltip_count: 1, series_ready: 2,
  };
  for (let generation = 1; generation <= 5; generation += 1) {
    const observed = await page.evaluate((value) => window.__reactFormatters.rerender(value), generation);
    expect(observed).toEqual({
      ...retained,
      legend_text: [`T${generation}:Margin`, `T${generation}:Sales`],
      legend_actions: [`A${generation} hide Margin`, `A${generation} hide Sales`],
    });
  }
  const point = await page.evaluate(() => window.__reactFormatters.point());
  await page.mouse.move(point.x, point.y);
  const tooltip = page.getByRole("tooltip");
  await expect(tooltip).toBeVisible();
  await expect(tooltip).toContainText("Sales: V5:42");
  await expect(tooltip).toContainText("Margin: D5:21");
  const after_hover = await page.evaluate(() => window.__reactFormatters.rerender(5));
  expect(after_hover).toMatchObject({ same_tooltip: true, tooltip_connected: true, tooltip_count: 1 });
  await page.evaluate(() => window.__reactFormatters.dispose());
});

test("React removing the first general pane leaves the second pane's legend and tooltip scoped to it", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const before = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.mountReactTwoPaneFixture();
  });
  expect(before).toEqual({
    pane_count: 3,
    pane_b_index: 2,
    legend_a_present: true,
    legend_a_titles: ["Alpha"],
    legend_b_titles: ["Beta", "Gamma"],
    same_legend_b: true,
    same_tooltip_b: true,
    tooltip_langs: ["x-a", "x-b"],
    general_series_count: 3,
  });
  const tooltip_b = page.locator('[role="tooltip"][lang="x-b"]');
  const tooltip_a = page.locator('[role="tooltip"][lang="x-a"]');
  const point_b = await page.evaluate(() => window.__reactTwoPanes.point_b());
  await page.mouse.move(point_b.x, point_b.y);
  await expect(tooltip_b).toBeVisible();
  await expect(tooltip_b).toContainText("Beta: 40");
  await expect(tooltip_b).toContainText("Gamma: 20");
  await expect(tooltip_b).not.toContainText("Alpha");
  await expect(tooltip_a).toBeHidden();
  await page.mouse.move(1200, 700);

  const after = await page.evaluate(() => window.__reactTwoPanes.remove_a());
  expect(after).toEqual({
    pane_count: 2,
    pane_b_index: 1,
    legend_a_present: false,
    legend_a_titles: [],
    legend_b_titles: ["Beta", "Gamma"],
    same_legend_b: true,
    same_tooltip_b: true,
    tooltip_langs: ["x-b"],
    general_series_count: 2,
  });
  const moved_b = await page.evaluate(() => window.__reactTwoPanes.point_b());
  await page.mouse.move(moved_b.x, moved_b.y);
  await expect(tooltip_b).toBeVisible();
  await expect(tooltip_b).toContainText("Beta: 40");
  await expect(tooltip_b).toContainText("Gamma: 20");
  await expect(tooltip_b).not.toContainText("Alpha");
  await expect(page.getByRole("tooltip")).toHaveCount(1);
  await page.evaluate(() => window.__reactTwoPanes.dispose());
});

test("React brush controls on two axes share one engine brush and survive structural axis replacement", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactDualBrush();
  });
  const month_range = { axis_id: "month", dimension: "x", range: { type: "category", from: "Feb", to: "Mar" } };
  expect(result.month_controlled).toEqual(month_range);
  // A null controlled range on another axis must not clear the active brush.
  expect(result.other_cleared).toEqual(month_range);
  expect(result.own_cleared).toBeNull();
  expect(result.sales_selected).toMatchObject({ axis_id: "sales", dimension: "y", range: { type: "numeric" } });
  // The controlled month control reports losing the brush once and does not re-take it.
  expect(result.not_stolen).toEqual({ axis_id: "sales", month_reports: [null] });
  expect(result.month_reported_other_axis).toBe(false);
  expect(result.replaced).toEqual({
    snapshot: null,
    axis_scale: "log",
    prior_axis_stale: true,
    reported: [null],
    sales_controls_retained: true,
    month_controls_retained: true,
    status: "No range selected",
  });
  expect(result.reselected.axis_scale).toBe("log");
  expect(result.reselected.snapshot).toMatchObject({ axis_id: "sales", dimension: "y", range: { type: "numeric" } });
  expect(result.month_changes_seen).toBe(true);
});

test("React MarketDashboard declarations match the equivalent raw public composition", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const fixture = await import("/dist/react_phase3_fixture.js");
    return fixture.exerciseReactImperativeParity();
  });
  expect(result.react.axes.map((axis) => axis.id)).toEqual(["month", "revenue"]);
  expect(result.react.series).toHaveLength(1);
  expect(result.react.series[0]).toMatchObject({
    kind: "column",
    options: { x_axis_id: "month", y_axis_id: "revenue", title: "Revenue", data_labels: true },
  });
  expect(result.react.series[0].rows.map((row) => [row.x_label, row.value, row.label])).toEqual([
    ["Jan", 42, "42"], ["Feb", 55, "55"], ["Mar", 48, "48"],
  ]);
  expect(result.react.references).toEqual([
    expect.objectContaining({ kind: "line", axis_id: "revenue", value: 50, color: "#f59e0b" }),
  ]);
  expect(result.react.legend).toHaveLength(1);
  expect(result.composed).toEqual(result.react);
  expect(result.direct).toEqual(result.react);
});

test("public pane composition rejects every invalid proposal atomically and applies none of its valid edits", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "width:640px;height:320px";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false, accessibility: false });
    const pane = chart.addPane({ preserve_empty: true, horizontal_domain: { type: "category", scale: "band" } });
    const index = pane.pane_index();
    const month = { id: "month", dimension: "x", position: "bottom", scale: "band" };
    const value = { id: "value", dimension: "y", position: "left", scale: "linear" };
    const alt = { id: "alt", dimension: "y", position: "right", scale: "linear" };
    const actual_options = { x_axis_id: "month", y_axis_id: "value", title: "Actual" };
    const bars_options = { x_axis_id: "month", y_axis_id: "alt", title: "Bars" };
    const actual_rows = [{ id: "jan", x: "Jan", y: 12 }, { id: "feb", x: "Feb", y: 18 }];
    const bars_rows = [{ id: "jan-b", x: "Jan", y: 3 }];
    const first = chart.compose_general_pane({
      pane,
      axes: [month, value, alt],
      series: [
        { key: "actual", kind: "xy_line", options: actual_options, data: actual_rows },
        { key: "bars", kind: "column", options: bars_options, data: bars_rows },
      ],
      references: [
        { key: "target", options: { kind: "line", axis_id: "value", value: 20 } },
        { key: "alt-target", options: { kind: "line", axis_id: "alt", value: 2 } },
      ],
    });
    const [actual, bars] = first.series.map((item) => item.handle);
    const [target, alt_target] = first.references.map((item) => item.handle);
    const actual_entry = (patch = {}) => ({
      key: "actual", current: actual, kind: "xy_line", options: actual_options, data: actual_rows, ...patch,
    });
    const bars_entry = { key: "bars", current: bars, kind: "column", options: bars_options, data: bars_rows };
    const target_entry = { key: "target", current: target, options: { kind: "line", axis_id: "value", value: 20 } };
    const alt_target_entry = (axis_id = "alt") => ({
      key: "alt-target", current: alt_target, options: { kind: "line", axis_id, value: 2 },
    });
    const valid_title = { options: { ...actual_options, title: "Should not apply" } };
    // Lines treat non-positive logarithmic values as path gaps, so the log rejection case uses
    // scatter marks, which require every Y value to be representable, on a continuous pane.
    const measure = chart.addPane({ preserve_empty: true, horizontal_domain: { type: "continuous", scale: "linear" } });
    const measure_x = { id: "measure-x", dimension: "x", position: "bottom", scale: "linear" };
    const measure_y = { id: "measure-y", dimension: "y", position: "left", scale: "linear" };
    const points_options = { x_axis_id: "measure-x", y_axis_id: "measure-y", title: "Points" };
    const trend_options = { x_axis_id: "measure-x", y_axis_id: "measure-y", title: "Trend" };
    const points_rows = [{ id: "p1", x: 1, y: 4 }, { id: "p2", x: 2, y: 9 }];
    const measured = chart.compose_general_pane({
      pane: measure,
      axes: [measure_x, measure_y],
      series: [
        { key: "points", kind: "scatter", options: points_options, data: points_rows },
        { key: "trend", kind: "xy_line", options: trend_options, data: points_rows },
      ],
    });
    const [points, trend] = measured.series.map((item) => item.handle);
    const rows_of = (series) => {
      const total = series.accessibility_snapshot(0, 0).total_rows;
      return Array.from({ length: total }, (_, row) => series.data_at(row));
    };
    const pane_snapshot = (pane_index) => ({
      axes: chart.axes(pane_index).map((axis) => axis.options()),
      series: chart.general_series_order(pane_index).map((series) => ({
        id: series.id, kind: series.kind, options: series.options(), rows: rows_of(series),
      })),
      references: chart.general_references(pane_index).map((reference) => ({
        id: reference.id, options: reference.options(),
      })),
    });
    const snapshot = () => JSON.stringify({
      category: pane_snapshot(index),
      measure: pane_snapshot(measure.pane_index()),
    });
    const cases = {
      log_axis_negative_data: {
        pane: measure,
        axes: [measure_x, { ...measure_y, scale: "log" }],
        series: [
          { key: "points", current: points, kind: "scatter", options: points_options,
            data: [{ id: "p1", x: 1, y: -4 }, { id: "p2", x: 2, y: 9 }] },
          { key: "trend", current: trend, kind: "xy_line", options: { ...trend_options, title: "Should not apply" },
            data: points_rows },
        ],
      },
      kind_incompatible_with_axes: {
        axes: [month, value, alt],
        series: [actual_entry(valid_title), bars_entry, {
          key: "points", kind: "scatter", options: { x_axis_id: "month", y_axis_id: "value" },
          data: [{ id: "p", x: 1, y: 2 }],
        }],
        references: [target_entry, alt_target_entry()],
      },
      reference_axis_missing: {
        axes: [month, value, alt],
        series: [actual_entry(valid_title), bars_entry],
        references: [target_entry, alt_target_entry("missing")],
      },
      reference_axis_removed_by_batch: {
        axes: [month, value],
        series: [actual_entry(valid_title)],
        references: [target_entry, alt_target_entry()],
      },
      axis_scale_invalid_for_domain: {
        axes: [month, value, alt, { id: "linear-x", dimension: "x", position: "top", scale: "linear" }],
        series: [actual_entry(valid_title), bars_entry],
        references: [target_entry, alt_target_entry()],
      },
      new_invalid_series_with_valid_edit: {
        axes: [month, value, alt],
        series: [actual_entry(valid_title), bars_entry, {
          key: "bad", kind: "column", options: { x_axis_id: "month", y_axis_id: "value", title: "Bad" },
          data: [{ id: "bad", x: 7, y: 1 }],
        }],
        references: [target_entry, alt_target_entry()],
      },
      invalid_data_replacement: {
        axes: [month, value, alt],
        series: [actual_entry({ data: [{ id: "jan", x: 7, y: 12 }] }), bars_entry],
        references: [target_entry, alt_target_entry()],
      },
    };
    const title_of = (series) => {
      try {
        return series.options().title;
      } catch (error) {
        return error.code;
      }
    };
    const before = snapshot();
    const outcomes = {};
    for (const [name, proposal] of Object.entries(cases)) {
      let error = null;
      try {
        chart.compose_general_pane({ pane, ...proposal });
      } catch (caught) {
        error = caught.message;
      }
      outcomes[name] = {
        error,
        unchanged: snapshot() === before,
        counts: [chart.axes(index).length, chart.general_series_order(index).length,
          chart.general_references(index).length],
        measure_counts: [chart.axes(measure.pane_index()).length,
          chart.general_series_order(measure.pane_index()).length],
        actual_title: title_of(actual),
        bars_title: title_of(bars),
        trend_title: title_of(trend),
        points_title: title_of(points),
        series_order: chart.general_series_order(index).map((series) => series.id),
        leaked_axis: chart.axis("value")?.options().scale !== "linear"
          || chart.axis("month")?.options().scale !== "band"
          || chart.axis("measure-y")?.options().scale !== "linear",
      };
    }
    let applied;
    try {
      const recovered = chart.compose_general_pane({
        pane,
        axes: [month, value, alt],
        series: [actual_entry({ options: { ...actual_options, title: "Applied" } }), bars_entry],
        references: [target_entry, alt_target_entry()],
      });
      applied = { same_actual: recovered.series[0].handle === actual, title: title_of(actual) };
    } catch (error) {
      applied = { error: error.message };
    }
    const expected_order = [actual.id, bars.id];
    chart.remove();
    host.remove();
    return { outcomes, applied, expected_order, before: JSON.parse(before) };
  });
  const expected_errors = {
    log_axis_negative_data: "logarithmic general-series Y values must be positive",
    kind_incompatible_with_axes: "scatter/bubble requires a continuous pane",
    reference_axis_missing: 'general reference axis "missing" does not exist',
    reference_axis_removed_by_batch: 'general reference axis "alt" does not exist',
    axis_scale_invalid_for_domain: "incompatible with the pane domain",
    new_invalid_series_with_valid_edit: "category X values must be strings",
    invalid_data_replacement: "category X values must be strings",
  };
  expect(result.before.category.series.map((series) => series.options.title)).toEqual(["Actual", "Bars"]);
  expect(result.before.category.references).toHaveLength(2);
  expect(result.before.measure.series.map((series) => series.options.title)).toEqual(["Points", "Trend"]);
  for (const [name, message] of Object.entries(expected_errors)) {
    const outcome = result.outcomes[name];
    expect(outcome.error, name).toContain(message);
    expect(outcome, name).toMatchObject({
      unchanged: true,
      counts: [3, 2, 2],
      measure_counts: [2, 2],
      actual_title: "Actual",
      bars_title: "Bars",
      trend_title: "Trend",
      points_title: "Points",
      series_order: result.expected_order,
      leaked_axis: false,
    });
  }
  expect(result.applied).toEqual({ same_actual: true, title: "Applied" });
});

test("public pane composition removes an axis with all its bindings and rejects removing a bound axis", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "width:640px;height:480px";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false, accessibility: false });
    const build = (prefix) => {
      const pane = chart.addPane({ preserve_empty: true, horizontal_domain: { type: "category", scale: "band" } });
      const axes = {
        month: { id: `${prefix}month`, dimension: "x", position: "bottom", scale: "band" },
        value: { id: `${prefix}value`, dimension: "y", position: "left", scale: "linear" },
        alt: { id: `${prefix}alt`, dimension: "y", position: "right", scale: "linear" },
      };
      const series_options = {
        actual: { x_axis_id: axes.month.id, y_axis_id: axes.value.id, title: "Actual" },
        extra: { x_axis_id: axes.month.id, y_axis_id: axes.value.id, title: "Extra" },
        bars: { x_axis_id: axes.month.id, y_axis_id: axes.alt.id, title: "Bars" },
      };
      const rows = { actual: [{ id: "a", x: "Jan", y: 12 }], extra: [{ id: "e", x: "Jan", y: 8 }],
        bars: [{ id: "b", x: "Jan", y: 3 }] };
      const reference_options = {
        target: { kind: "line", axis_id: axes.value.id, value: 20 },
        floor: { kind: "line", axis_id: axes.value.id, value: 1 },
        alt_target: { kind: "line", axis_id: axes.alt.id, value: 2 },
      };
      const composed = chart.compose_general_pane({
        pane,
        axes: [axes.month, axes.value, axes.alt],
        series: [
          { key: "actual", kind: "xy_line", options: series_options.actual, data: rows.actual },
          { key: "bars", kind: "column", options: series_options.bars, data: rows.bars },
          { key: "extra", kind: "xy_line", options: series_options.extra, data: rows.extra },
        ],
        references: [
          { key: "target", options: reference_options.target },
          { key: "alt_target", options: reference_options.alt_target },
          { key: "floor", options: reference_options.floor },
        ],
      });
      const series = Object.fromEntries(composed.series.map(({ key, handle }) => [key, handle]));
      const references = Object.fromEntries(composed.references.map(({ key, handle }) => [key, handle]));
      const series_entry = (key, options = series_options[key]) => ({
        key, current: series[key], kind: series[key].kind, options, data: rows[key],
      });
      const reference_entry = (key, options = reference_options[key]) => ({
        key, current: references[key], options,
      });
      return { pane, axes, series, references, series_options, reference_options, series_entry, reference_entry };
    };
    const stale = (handle) => {
      try {
        handle.options();
        return false;
      } catch (error) {
        return error.code === "stale_handle";
      }
    };
    const state = (built) => {
      const index = built.pane.pane_index();
      return {
        axes: chart.axes(index).map((axis) => axis.options().id).sort(),
        series: chart.general_series_order(index).map((series) => series.id),
        references: chart.general_references(index).map((reference) => reference.id),
        options: JSON.stringify(chart.general_series_order(index).map((series) => series.options())),
      };
    };
    const removal = (built, axis_order, series_keys, reference_keys) => {
      const before_bars = built.series.bars;
      const composed = chart.compose_general_pane({
        pane: built.pane,
        axes: axis_order.map((key) => built.axes[key]),
        series: series_keys.map((key) => built.series_entry(key)),
        references: reference_keys.map((key) => built.reference_entry(key)),
      });
      const index = built.pane.pane_index();
      return {
        axes: chart.axes(index).map((axis) => axis.options().id).sort(),
        series_retained: composed.series.every(({ key, handle }) => handle === built.series[key]),
        series_order: chart.general_series_order(index).map((series) => series.id),
        expected_order: series_keys.map((key) => built.series[key].id),
        reference_ids: chart.general_references(index).map((reference) => reference.id).sort(),
        expected_references: reference_keys.map((key) => built.references[key].id).sort(),
        removed_axis_gone: chart.axis(built.axes.alt.id) === null,
        removed_series_stale: stale(before_bars),
      };
    };
    const forward = removal(build("forward-"), ["month", "value"], ["actual", "extra"], ["target", "floor"]);
    const reversed = removal(build("reversed-"), ["value", "month"], ["extra", "actual"], ["floor", "target"]);

    const bound = build("");
    const before = state(bound);
    const failures = {};
    const attempt = (name, proposal) => {
      let error = null;
      try {
        chart.compose_general_pane({ pane: bound.pane, ...proposal });
      } catch (caught) {
        error = caught.message;
      }
      const after = state(bound);
      failures[name] = { error, unchanged: JSON.stringify(after) === JSON.stringify(before),
        value_axis_live: chart.axis("value") !== null };
    };
    attempt("series_still_bound", {
      axes: [bound.axes.month, bound.axes.alt],
      series: [bound.series_entry("actual"), bound.series_entry("bars")],
      references: [bound.reference_entry("alt_target")],
    });
    attempt("reference_still_bound", {
      axes: [bound.axes.month, bound.axes.alt],
      series: [
        bound.series_entry("actual", { ...bound.series_options.actual, y_axis_id: "alt" }),
        bound.series_entry("bars"),
      ],
      references: [bound.reference_entry("target"), bound.reference_entry("alt_target")],
    });
    chart.remove();
    host.remove();
    return { forward, reversed, failures };
  });
  for (const [name, outcome] of Object.entries({ forward: result.forward, reversed: result.reversed })) {
    expect(outcome.series_order, name).toEqual(outcome.expected_order);
    expect(outcome.reference_ids, name).toEqual(outcome.expected_references);
    expect(outcome, name).toMatchObject({
      series_retained: true,
      removed_axis_gone: true,
      removed_series_stale: true,
    });
  }
  expect(result.forward.axes).toEqual(["forward-month", "forward-value"]);
  expect(result.reversed.axes).toEqual(["reversed-month", "reversed-value"]);
  expect(result.failures.series_still_bound.error).toContain('general series axis "value" does not exist');
  expect(result.failures.reference_still_bound.error).toContain('general reference axis "value" does not exist');
  for (const outcome of Object.values(result.failures)) {
    expect(outcome).toMatchObject({ unchanged: true, value_axis_live: true });
  }
});

test("camel-case aliases share the original chart and series handles", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { createChart, create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "480px", height: "320px" });
    document.body.appendChild(host);
    const chart = await createChart(host, { backend: "canvas2d", autoSize: false });
    try {
      const pane = chart.addPane({ preserve_empty: true, horizontal_domain: { type: "category", scale: "band" } });
      chart.addAxis({ id: "category", pane: pane.pane_index(), dimension: "x", scale: "band" });
      chart.addAxis({ id: "value", pane: pane.pane_index(), dimension: "y", scale: "linear" });
      const series = chart.addSeries("column", { pane: pane.pane_index(), x_axis_id: "category", y_axis_id: "value" });
      series.setData([{ id: "a", x: "A", y: 3 }]);
      series.updateData([{ id: "a", x: "A", y: 7 }]);
      const data = series.data_at(0);
      const alias_data = series.dataAt(0);
      const financial = chart.addSeries("candlestick");
      financial.setData([{ time: 1735689600, open: 1, high: 3, low: 1, close: 2 }]);
      const same_financial_data = financial.data()[0]?.close === 2;
      const state = chart.exportState();
      return {
        exported_create_alias: createChart !== create_chart,
        same_series_data: data?.value === 7 && alias_data?.value === 7,
        same_financial_data,
        state_has_series: state !== null,
        same_scale_handle: chart.timeScale() === chart.time_scale(),
      };
    } finally {
      chart.remove();
      host.remove();
    }
  });
  expect(result).toEqual({
    exported_create_alias: false,
    same_series_data: true,
    same_financial_data: true,
    state_has_series: true,
    same_scale_handle: true,
  });
});

test("public category-column and XY-scatter slices share the chart lifecycle", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, {
      position: "fixed",
      width: "640px",
      height: "480px",
      left: "0",
      top: "0",
      zIndex: "10000",
    });
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(640, 480, 1);
    const lifecycle = [];
    chart.subscribe_series_added(({ series, pane_index }) => lifecycle.push(["added", series.kind ?? series.series_type(), pane_index]));
    chart.subscribe_series_removed(({ series, pane_index }) => lifecycle.push(["removed", series.kind ?? series.series_type(), pane_index]));

    const category_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "category", scale: "band" },
    });
    chart.add_axis({ id: "month", pane: category_pane.pane_index(), dimension: "x", scale: "band" });
    chart.add_axis({ id: "revenue", pane: category_pane.pane_index(), dimension: "y", scale: "linear" });
    const columns = chart.add_series("column", {
      pane: category_pane.pane_index(),
      x_axis_id: "month",
      y_axis_id: "revenue",
      title: "Revenue",
      color: "#267f99",
      data_labels: true,
    });
    columns.set_data([
      { id: "jan", x: "Jan", y: 42, label: "January" },
      { x: "Feb", y: null },
      { id: "mar", x: "Mar", y: -17 },
    ]);

    const scatter_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    const x_axis = chart.add_axis({ id: "sample-x", pane: scatter_pane.pane_index(), dimension: "x", scale: "linear" });
    const y_axis = chart.add_axis({ id: "sample-y", pane: scatter_pane.pane_index(), dimension: "y", scale: "symlog" });
    const scatter = chart.add_series("scatter", {
      pane: scatter_pane.pane_index(),
      x_axis_id: "sample-x",
      y_axis_id: "sample-y",
      point_radius: 5,
      title: "Samples",
      color: "#7d52f4",
      data_labels: true,
    });
    scatter.set_data_typed({
      ids: [101, 102, 103],
      labels: [null, "Center", null],
      x: new Float64Array([-10, 0, 10]),
      y: new Float64Array([-5, 0, 5]),
    });

    chart.resize(640, 480, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));

    let hit = null;
    let hit_point = null;
    const geometry = scatter_pane.get_geometry();
    for (let y = geometry.top + 6; y <= geometry.top + geometry.height - 6 && hit === null; y += 2) {
      for (let x = 0; x <= geometry.width; x += 2) {
        const candidate = chart.general_hit_test(scatter_pane.pane_index(), x, y);
        if (candidate?.series === scatter.id) {
          hit = candidate;
          hit_point = { x, y };
          break;
        }
      }
    }

    let hover_event = null;
    let click_event = null;
    chart.subscribe_crosshair_move((params) => {
      if (params.general_hit !== null) {
        hover_event = { hit: params.general_hit, kind: params.hovered_series?.kind ?? null };
      }
    });
    chart.subscribe_click((params) => {
      click_event = params.general_hit;
    });
    const overlay = host.querySelectorAll("canvas")[3];
    const browser_x = hit_point.x + geometry.left;
    overlay.dispatchEvent(new PointerEvent("pointermove", {
      clientX: browser_x,
      clientY: hit_point.y,
      pointerId: 1,
      pointerType: "mouse",
      isPrimary: true,
      buttons: 0,
      bubbles: true,
    }));
    for (const [type, buttons] of [["pointerdown", 1], ["pointerup", 0]]) {
      overlay.dispatchEvent(new PointerEvent(type, {
        clientX: browser_x,
        clientY: hit_point.y,
        pointerId: 1,
        pointerType: "mouse",
        isPrimary: true,
        button: 0,
        buttons,
        detail: 1,
        bubbles: true,
      }));
    }
    await new Promise((resolve) => requestAnimationFrame(resolve));

    x_axis.zoom(2, 0);
    x_axis.pan(0.25);
    x_axis.reset_view();
    const blocked_axis_remove = chart.remove_axis("sample-x");
    const before_remove = {
      panes: chart.panes().length,
      axes: chart.axes().map((axis) => axis.id),
      column_row: columns.data_at(0),
      column_missing: columns.data_at(1),
      scatter_row: scatter.data_at(2),
      scatter_accessibility: scatter.accessibility_snapshot(1, 2),
      hit,
      hover_event,
      click_event,
      selected_hit: scatter.selected_hit(),
      chart_selected_hit: chart.general_selected_hit(),
      category_series: category_pane.get_series().map((series) => series.kind ?? series.series_type()),
      scatter_series: scatter_pane.get_series().map((series) => series.kind ?? series.series_type()),
      screenshot: chart.take_screenshot().toDataURL().length,
      blocked_axis_remove,
    };

    const before_custom_label = chart.take_screenshot().toDataURL();
    x_axis.apply_options({ grid_visible: false, zero_line: false });
    y_axis.apply_options({ grid_visible: false, zero_line: false });
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const grid_policy_changed = chart.take_screenshot().toDataURL() !== before_custom_label;
    x_axis.apply_options({ grid_visible: true, zero_line: true });
    y_axis.apply_options({ grid_visible: true, zero_line: true });
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    scatter.update_data_typed({
      ids: [102],
      labels: ["Zero marker"],
      x: new Float64Array([0]),
      y: new Float64Array([0]),
    });
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const custom_label_changed = chart.take_screenshot().toDataURL() !== before_custom_label;
    const updated_custom_label = scatter.data_at(1)?.label;
    let rejected_label = null;
    try {
      scatter.update_data_typed({
        ids: [102],
        labels: ["x".repeat(4097)],
        x: new Float64Array([0]),
        y: new Float64Array([99]),
      });
    } catch (error) {
      rejected_label = error.code;
    }
    const after_rejected_label = scatter.data_at(1);

    let rejected_update = null;
    try {
      scatter.update_data([
        { id: 105, x: 12, y: 7 },
        { id: 105, x: 13, y: 8 },
      ]);
    } catch (error) {
      rejected_update = error.code;
    }
    const after_rejected_update = scatter.accessibility_snapshot(0, 10);
    scatter.update_data_typed({
      ids: [102, 104],
      x: new Float64Array([0, 11]),
      y: new Float64Array([7, 6]),
    }, { max_rows: 3 });
    columns.update_data([
      { id: "jan", x: "Jan", y: 43 },
      { id: "apr", x: "Apr", y: 9, label: "April" },
    ], { max_rows: 3 });
    const after_update = {
      scatter: scatter.accessibility_snapshot(0, 10),
      columns: columns.accessibility_snapshot(0, 10),
      selected: scatter.selected_hit(),
    };

    scatter.remove();
    const removed_axis = x_axis.remove();
    const replacement_x_axis = chart.add_axis({
      id: "sample-x",
      pane: scatter_pane.pane_index(),
      dimension: "x",
      scale: "linear",
      title: "Replacement X",
    });
    let stale_axis_code = null;
    try { x_axis.options(); } catch (error) { stale_axis_code = error.code; }
    const replacement_axis_title = replacement_x_axis.options().title;
    replacement_x_axis.remove();
    chart.remove_axis("sample-y");
    chart.remove_pane(scatter_pane.pane_index());
    columns.remove();
    chart.remove_axis("month");
    chart.remove_axis("revenue");
    chart.remove_pane(category_pane.pane_index());
    const remaining_panes = chart.panes().length;
    chart.remove();
    host.remove();
    return {
      before_remove,
      grid_policy_changed,
      custom_label_changed,
      updated_custom_label,
      rejected_label,
      after_rejected_label,
      rejected_update,
      after_rejected_update,
      after_update,
      removed_axis,
      stale_axis_code,
      replacement_axis_title,
      remaining_panes,
      lifecycle,
    };
  });

  expect(result.before_remove.panes).toBe(3);
  expect(result.before_remove.axes).toEqual(["month", "revenue", "sample-x", "sample-y"]);
  expect(result.before_remove.column_row).toMatchObject({ row_id: "jan", label: "January", value: 42 });
  expect(result.before_remove.column_missing).toMatchObject({ row_id: { generated: "1" }, x_label: "Feb", value: null });
  expect(result.before_remove.scatter_row).toMatchObject({ row_id: 103, x_label: "10", value: 5 });
  expect(result.before_remove.scatter_accessibility).toMatchObject({
    total_rows: 3,
    offset: 1,
    items: [
      { row: 1, row_id: 102, x_label: "0", label: "Center", value: 0 },
      { row: 2, row_id: 103, x_label: "10", value: 5 },
    ],
  });
  expect(result.before_remove.hit).toMatchObject({ series: expect.any(Number), row_id: expect.any(Number) });
  expect(result.before_remove.hover_event).toMatchObject({
    hit: { series: expect.any(Number), row_id: expect.any(Number) },
    kind: "scatter",
  });
  expect(result.before_remove.click_event).toMatchObject({ series: expect.any(Number), row_id: expect.any(Number) });
  expect(result.before_remove.selected_hit).toEqual(result.before_remove.chart_selected_hit);
  expect(result.before_remove.selected_hit).toMatchObject({ series: expect.any(Number), row_id: expect.any(Number) });
  expect(result.before_remove.category_series).toEqual(["column"]);
  expect(result.before_remove.scatter_series).toEqual(["scatter"]);
  expect(result.before_remove.screenshot).toBeGreaterThan(1000);
  expect(result.before_remove.blocked_axis_remove).toBe(false);
  expect(result.grid_policy_changed).toBe(true);
  expect(result.custom_label_changed).toBe(true);
  expect(result.updated_custom_label).toBe("Zero marker");
  expect(result.rejected_label).toBe("resource_limit");
  expect(result.after_rejected_label).toMatchObject({ row_id: 102, value: 0, label: "Zero marker" });
  expect(result.rejected_update).toBe("invalid_data");
  expect(result.after_rejected_update.total_rows).toBe(3);
  expect(result.after_rejected_update.items.map((item) => item.row_id)).toEqual([101, 102, 103]);
  expect(result.after_update.scatter.items).toMatchObject([
    { row_id: 102, x_label: "0", label: null, value: 7 },
    { row_id: 103, x_label: "10", value: 5 },
    { row_id: 104, x_label: "11", value: 6 },
  ]);
  if (result.before_remove.selected_hit.row_id === 101) {
    expect(result.after_update.selected).toBeNull();
  } else {
    expect(result.after_update.selected).toMatchObject({
      row_id: result.before_remove.selected_hit.row_id,
      row: result.before_remove.selected_hit.row - 1,
    });
  }
  expect(result.after_update.columns.items).toMatchObject([
    { x_label: "Feb", value: null },
    { row_id: "mar", x_label: "Mar", value: -17 },
    { row_id: "apr", x_label: "Apr", label: "April", value: 9 },
  ]);
  expect(result.removed_axis).toBe(true);
  expect(result.stale_axis_code).toBe("stale_handle");
  expect(result.replacement_axis_title).toBe("Replacement X");
  expect(result.remaining_panes).toBe(1);
  expect(result.lifecycle).toEqual([
    ["added", "column", 1],
    ["added", "scatter", 2],
    ["removed", "scatter", 2],
    ["removed", "column", 1],
  ]);
});

test("general path styles, interpolation, missing connections, and point markers round-trip", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "640px", height: "360px" });
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    try {
      const pane = chart.add_pane({
        preserve_empty: true,
        horizontal_domain: { type: "continuous", scale: "linear" },
      });
      chart.add_axis({ id: "style-x", pane: pane.pane_index(), dimension: "x", scale: "linear" });
      chart.add_axis({ id: "style-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
      const series = chart.add_series("xy_line", {
        pane: pane.pane_index(), x_axis_id: "style-x", y_axis_id: "style-y",
        line_width: 2, line_style: "solid",
      });
      series.set_data([{ x: 0, y: 1 }, { x: 1, y: 3 }, { x: 2, y: 2 }]);
      series.apply_options({
        line_width: 4, line_style: "dashed", interpolation: "curved",
        connect_missing: true, point_markers: true, point_symbol: "diamond", point_radius: 7,
      });
      const steps = [];
      for (const interpolation of ["step_before", "step_middle", "step_after", "step", "monotone", "natural"]) {
        series.apply_options({ interpolation });
        steps.push(series.options().interpolation);
      }
      series.apply_options({ interpolation: "curved" });
      return { options: series.options(), steps };
    } finally {
      chart.remove();
      host.remove();
    }
  });
  expect(result.options.line_width).toBe(4);
  expect(result.options.line_style).toBe("dashed");
  expect(result.options.interpolation).toBe("curved");
  expect(result.options.connect_missing).toBe(true);
  expect(result.options.point_markers).toBe(true);
  expect(result.options.point_symbol).toBe("diamond");
  expect(result.options.point_radius).toBe(7);
  expect(result.steps).toEqual(["step_before", "step_middle", "step_after", "step", "monotone", "natural"]);
});

test("public path marker toggle keeps chosen radius, rows, series, and view", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "640px", height: "360px" });
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    try {
      const pane = chart.add_pane({
        preserve_empty: true, horizontal_domain: { type: "continuous", scale: "linear" },
      });
      chart.add_axis({ id: "toggle-x", pane: pane.pane_index(), dimension: "x", scale: "linear" });
      chart.add_axis({ id: "toggle-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
      const series = chart.add_series("xy_line", {
        pane: pane.pane_index(), x_axis_id: "toggle-x", y_axis_id: "toggle-y",
      });
      series.set_data([{ id: "a", x: 0, y: 2 }, { id: "b", x: 1, y: 4 }]);
      series.apply_options({ point_markers: true, point_radius: 7 });
      const before = chart.export_state();
      series.apply_options({ point_markers: false });
      const dormant = chart.export_state();
      const disabled = series.options();
      series.apply_options({ point_markers: true });
      const restored = chart.export_state();
      let invalid;
      try {
        series.apply_options({ point_radius: 1000 });
      } catch (error) {
        invalid = error.code;
      }
      return {
        same_series: before.series[0].dataset === dormant.series[0].dataset
          && before.series[0].dataset === restored.series[0].dataset,
        same_data: JSON.stringify(before.datasets) === JSON.stringify(dormant.datasets),
        same_view: JSON.stringify(before.axes) === JSON.stringify(dormant.axes),
        restored: JSON.stringify(restored) === JSON.stringify(before),
        atomic: JSON.stringify(chart.export_state()) === JSON.stringify(before),
        disabled, invalid, id: series.id,
      };
    } finally {
      chart.remove();
      host.remove();
    }
  });
  expect(result.disabled).toMatchObject({ point_markers: false, point_radius: 7 });
  expect(result.same_series).toBe(true);
  expect(result.same_data).toBe(true);
  expect(result.same_view).toBe(true);
  expect(result.restored).toBe(true);
  expect(result.atomic).toBe(true);
  expect(result.invalid).toBe("invalid_options");
});

test("public V2 restore accepts older dormant radius, width, and style combinations", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const hosts = [];
    const charts = [];
    const create = async () => {
      const host = document.createElement("div");
      Object.assign(host.style, { width: "640px", height: "360px" });
      document.body.appendChild(host);
      hosts.push(host);
      const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
      charts.push(chart);
      return chart;
    };
    try {
      const source = await create();
      const pane = source.add_pane({
        preserve_empty: true, horizontal_domain: { type: "category", scale: "band" },
      });
      source.add_axis({ id: "old-x", pane: pane.pane_index(), dimension: "x", scale: "band" });
      source.add_axis({ id: "old-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
      const line = source.add_series("xy_line", {
        pane: pane.pane_index(), x_axis_id: "old-x", y_axis_id: "old-y",
      });
      line.set_data([{ id: "a", x: "A", y: 2 }]);
      const column = source.add_series("column", {
        pane: pane.pane_index(), x_axis_id: "old-x", y_axis_id: "old-y",
      });
      column.set_data([{ id: "b", x: "A", y: 4 }]);
      const baseline = source.export_state();
      const values = [];
      for (const [index, field, value] of [
        [0, "point_radius", 7], [1, "line_width", 5], [1, "line_style", "Dashed"],
      ]) {
        const old = structuredClone(baseline);
        old.series[index][field] = value;
        for (const series of old.series) {
          for (const newer of [
            "fill_gradient", "baseline_policy", "bar_gap", "bar_max_width",
            "bar_corner_radius", "heatmap_value_domain", "heatmap_low_color",
            "heatmap_high_color", "box_fill_color", "box_median_color",
          ]) delete series[newer];
        }
        const target = await create();
        target.import_state(old);
        const saved = target.export_state();
        values.push([saved.series[index][field], saved.datasets.length,
          saved.series.length, saved.schema_version]);
      }
      return values;
    } finally {
      for (const chart of charts) chart.remove();
      for (const host of hosts) host.remove();
    }
  });
  expect(result).toEqual([[7, 2, 2, 2], [5, 2, 2, 2], ["Dashed", 2, 2, 2]]);
});

test("public area stack patches retain dormant baselines and restore them on unstack", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "640px", height: "360px" });
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    try {
      const pane = chart.add_pane({
        preserve_empty: true, horizontal_domain: { type: "continuous", scale: "linear" },
      });
      chart.add_axis({ id: "stack-x", pane: pane.pane_index(), dimension: "x", scale: "linear" });
      chart.add_axis({ id: "stack-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
      const values = [];
      for (const baseline of [{ baseline_value: 1.5 }, { baseline_policy: "domain_max" }]) {
        const series = chart.add_series("xy_area", {
          pane: pane.pane_index(), x_axis_id: "stack-x", y_axis_id: "stack-y", ...baseline,
        });
        series.set_data([{ id: "a", x: 0, y: 2 }, { id: "b", x: 1, y: 4 }]);
        const before = chart.export_state();
        series.apply_options({ stack_id: "stack" });
        const stacked = chart.export_state();
        let invalid;
        try {
          series.apply_options({ baseline_value: 1.5, baseline_policy: "domain_min" });
        } catch (error) {
          invalid = error.code;
        }
        const atomic = JSON.stringify(chart.export_state()) === JSON.stringify(stacked);
        series.apply_options({ stack_id: null });
        values.push({
          options: series.options(), stacked: stacked.series.at(-1),
          same_data: JSON.stringify(before.datasets) === JSON.stringify(chart.export_state().datasets),
          same_series: before.series.at(-1).dataset === stacked.series.at(-1).dataset,
          restored: JSON.stringify(chart.export_state()) === JSON.stringify(before),
          invalid, atomic,
        });
        series.remove();
      }
      return values;
    } finally {
      chart.remove();
      host.remove();
    }
  });
  for (const [index, field, expected] of [[0, "baseline_value", 1.5], [1, "baseline_policy", "domain_max"]]) {
    expect(result[index].options[field]).toBe(expected);
    expect(result[index].stacked.stack_id).toBe("stack");
    expect(result[index].stacked[field]).toBe(index ? "DomainMax" : expected);
    expect(result[index]).toMatchObject({ same_data: true, same_series: true, restored: true, invalid: "invalid_options", atomic: true });
  }
});

test("public V2 import retains pre-G3 stacked baseline and zero-radius states", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const hosts = [];
    const charts = [];
    const create = async () => {
      const host = document.createElement("div");
      Object.assign(host.style, { width: "640px", height: "360px" });
      document.body.appendChild(host);
      hosts.push(host);
      const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
      charts.push(chart);
      return chart;
    };
    try {
      const source = await create();
      const pane = source.add_pane({
        preserve_empty: true, horizontal_domain: { type: "continuous", scale: "linear" },
      });
      source.add_axis({ id: "old-x", pane: pane.pane_index(), dimension: "x", scale: "linear" });
      source.add_axis({ id: "old-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
      for (const kind of ["xy_area", "xy_line", "scatter", "error_bar"]) {
        const series = source.add_series(kind, {
          pane: pane.pane_index(), x_axis_id: "old-x", y_axis_id: "old-y",
        });
        series.set_data([{ id: "a", x: 0, y: 2 }, { id: "b", x: 1, y: 4 }]);
      }
      const old = source.export_state();
      old.series[0].stack_id = "stack";
      old.series[0].baseline_value = 1.5;
      old.series[1].point_radius = 0;
      old.series[3].point_radius = 0;
      for (const series of old.series) {
        for (const field of [
          "fill_gradient", "baseline_policy", "bar_gap", "bar_max_width",
          "bar_corner_radius", "heatmap_value_domain", "heatmap_low_color",
          "heatmap_high_color", "box_fill_color", "box_median_color",
        ]) delete series[field];
      }
      const target = await create();
      target.import_state(old);
      const saved = target.export_state();
      const area = target.panes().flatMap((entry) => entry.get_series()).find((entry) => entry.kind === "xy_area");
      area.apply_options({ stack_id: null });
      const unstacked = area.options();
      const invalid = structuredClone(saved);
      invalid.series[2].point_radius = 0;
      const untouched = await create();
      const before = JSON.stringify(untouched.export_state());
      let error;
      try { untouched.import_state(invalid); } catch (failure) { error = failure.code; }
      return {
        values: saved.series.map(({ baseline_value, point_radius, stack_id }) => ({ baseline_value, point_radius, stack_id })),
        unstacked: unstacked.baseline_value,
        invalid: error,
        atomic: JSON.stringify(untouched.export_state()) === before,
      };
    } finally {
      for (const chart of charts) chart.remove();
      for (const host of hosts) host.remove();
    }
  });
  expect(result.values[0]).toMatchObject({ baseline_value: 1.5, stack_id: "stack" });
  expect(result.values[1].point_radius).toBe(0);
  expect(result.values[3].point_radius).toBe(0);
  expect(result).toMatchObject({ unstacked: 1.5, invalid: "invalid_options", atomic: true });
});

test("general area baselines and fill opacity round-trip through the public browser API", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "640px", height: "360px" });
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    try {
      const pane = chart.add_pane({
        preserve_empty: true,
        horizontal_domain: { type: "continuous", scale: "linear" },
      });
      chart.add_axis({ id: "baseline-x", pane: pane.pane_index(), dimension: "x", scale: "linear" });
      chart.add_axis({ id: "baseline-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
      const series = chart.add_series("xy_area", {
        pane: pane.pane_index(), x_axis_id: "baseline-x", y_axis_id: "baseline-y",
        baseline_value: 1.5, fill_opacity: 0.5,
      });
      series.set_data([{ x: 0, y: 1 }, { x: 1, y: 3 }, { x: 2, y: 2 }]);
      const domain_area = chart.add_series("xy_area", {
        pane: pane.pane_index(), x_axis_id: "baseline-x", y_axis_id: "baseline-y",
        baseline_policy: "domain_min",
      });
      domain_area.set_data([{ x: 0, y: 2 }, { x: 1, y: 4 }]);
      let invalid_baseline = null;
      try {
        chart.add_series("xy_area", {
          pane: pane.pane_index(), x_axis_id: "baseline-x", y_axis_id: "baseline-y",
          baseline_value: 1.5, baseline_policy: "domain_max",
        });
      } catch (error) {
        invalid_baseline = error.code;
      }
      const state = chart.export_state();
      const restored_host = document.createElement("div");
      document.body.appendChild(restored_host);
      const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
      restored.import_state(state);
      const restored_policy = restored.panes().flatMap((entry) => entry.get_series())
        .filter((item) => item.kind === "xy_area")
        .map((item) => item.options().baseline_policy);
      restored.remove();
      restored_host.remove();
      return {
        value: series.options().baseline_value,
        opacity: series.options().fill_opacity,
        policy: domain_area.options().baseline_policy,
        invalid_baseline,
        persisted_policy: state.series.filter((item) => item.kind === "XyArea")
          .map((item) => item.baseline_policy),
        restored_policy,
      };
    } finally {
      chart.remove();
      host.remove();
    }
  });
  expect(result.value).toBe(1.5);
  expect(result.opacity).toBe(0.5);
  expect(result.policy).toBe("domain_min");
  expect(result.invalid_baseline).toBe("invalid_options");
  expect(result.persisted_policy).toEqual(["Zero", "DomainMin"]);
  expect(result.restored_policy).toEqual(["zero", "domain_min"]);
});

test("public linear axes render and navigate the complete finite numeric domain", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const page_errors = [];
  page.on("pageerror", (error) => page_errors.push(error.message));

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "640px", height: "400px" });
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(640, 400, 1);
    const pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    const x_axis = chart.add_axis({
      id: "extreme-x",
      pane: pane.pane_index(),
      dimension: "x",
      scale: "linear",
      domain: [-Number.MAX_VALUE, Number.MAX_VALUE],
    });
    chart.add_axis({
      id: "extreme-y",
      pane: pane.pane_index(),
      dimension: "y",
      scale: "linear",
      domain: [-1, 1],
    });
    const scatter = chart.add_series("scatter", {
      pane: pane.pane_index(),
      x_axis_id: "extreme-x",
      y_axis_id: "extreme-y",
      point_radius: 6,
    });
    scatter.set_data_typed({
      ids: [1, 2, 3],
      x: new Float64Array([-Number.MAX_VALUE, 0, Number.MAX_VALUE]),
      y: new Float64Array([-0.5, 0, 0.5]),
    });
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));

    const before = chart.take_screenshot().toDataURL();
    const geometry = pane.get_geometry();
    const hit_rows = new Set();
    for (let y = geometry.top; y <= geometry.top + geometry.height; y += 2) {
      for (let x = 0; x <= geometry.width; x += 2) {
        const hit = chart.general_hit_test(pane.pane_index(), x, y);
        if (hit?.series === scatter.id) hit_rows.add(hit.row_id);
      }
    }

    x_axis.zoom(2, 0);
    x_axis.pan(0.5);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const after = chart.take_screenshot().toDataURL();
    const accessibility = scatter.accessibility_snapshot(0, 10);
    chart.remove();
    host.remove();
    return {
      before_length: before.length,
      changed_after_navigation: before !== after,
      hit_rows: [...hit_rows].sort(),
      values: accessibility.items.map(({ x_label, value }) => ({ x: Number(x_label), value })),
    };
  });

  expect(page_errors).toEqual([]);
  expect(result.before_length).toBeGreaterThan(1000);
  expect(result.changed_after_navigation).toBe(true);
  expect(result.hit_rows).toEqual([1, 2, 3]);
  expect(result.values).toEqual([
    { x: -Number.MAX_VALUE, value: -0.5 },
    { x: 0, value: 0 },
    { x: Number.MAX_VALUE, value: 0.5 },
  ]);
});

test("public general axes retain typed explicit ticks and formatted labels", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "640px", height: "420px" });
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(640, 420, 1);
    const pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    const x_axis = chart.add_axis({
      id: "explicit-x",
      pane: pane.pane_index(),
      dimension: "x",
      scale: "linear",
      domain: [0, 10],
      domain_padding: 0.1,
      ticks: [
        { type: "numeric", value: 0, label: "Floor" },
        { type: "numeric", value: 5 },
        { type: "numeric", value: 20, label: "Clipped" },
      ],
    });
    chart.add_axis({
      id: "explicit-y",
      pane: pane.pane_index(),
      dimension: "y",
      scale: "linear",
      domain: [0, 10],
    });
    const scatter = chart.add_series("scatter", {
      pane: pane.pane_index(), x_axis_id: "explicit-x", y_axis_id: "explicit-y",
    });
    scatter.set_data([{ x: 0, y: 1 }, { x: 5, y: 5 }, { x: 10, y: 9 }]);

    const temporal_pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "temporal" } });
    const jan1 = new Date("2026-01-01T00:00:00.000Z");
    const jan2 = new Date("2026-01-02T00:00:00.000Z");
    const temporal_axis = chart.add_axis({
      id: "explicit-time",
      pane: temporal_pane.pane_index(),
      dimension: "x",
      scale: "temporal",
      domain: [jan1, jan2],
      ticks: [{ type: "temporal", value: jan1, label: "Open" }],
    });

    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const before = chart.take_screenshot().toDataURL();
    const initial_token = x_axis.options();
    x_axis.apply_options({
      ticks: [
        { type: "numeric", value: 0, label: "Baseline" },
        { type: "numeric", value: 10, label: "Ceiling" },
      ],
    });
    await new Promise((resolve) => requestAnimationFrame(resolve));
    const changed = before !== chart.take_screenshot().toDataURL();
    let rejected = null;
    try {
      x_axis.apply_options({ tick_count: 2 });
    } catch (error) {
      rejected = error.code;
    }
    let rejected_temporal_padding = null;
    try {
      temporal_axis.apply_options({ domain_padding: 0.1 });
    } catch (error) {
      rejected_temporal_padding = error.code;
    }
    const state = chart.export_state();
    const output = {
      initial_ticks: initial_token.ticks,
      initial_padding: initial_token.domain_padding,
      updated_ticks: x_axis.options().ticks,
      updated_padding: x_axis.options().domain_padding,
      temporal_ticks: temporal_axis.options().ticks,
      temporal_padding: temporal_axis.options().domain_padding,
      changed,
      rejected,
      rejected_temporal_padding,
      persisted_ticks: state.axes.find((axis) => axis.id === "explicit-x").ticks,
      persisted_padding: state.axes.find((axis) => axis.id === "explicit-x").domain_padding,
    };
    chart.remove();
    host.remove();
    return output;
  });

  expect(result).toEqual({
    initial_ticks: [
      { type: "numeric", value: 0, label: "Floor" },
      { type: "numeric", value: 5 },
      { type: "numeric", value: 20, label: "Clipped" },
    ],
    initial_padding: 0.1,
    updated_ticks: [
      { type: "numeric", value: 0, label: "Baseline" },
      { type: "numeric", value: 10, label: "Ceiling" },
    ],
    updated_padding: 0.1,
    temporal_ticks: [{ type: "temporal", value: 1767225600000, label: "Open" }],
    temporal_padding: 0,
    changed: true,
    rejected: "invalid_options",
    rejected_temporal_padding: "invalid_options",
    persisted_ticks: [
      { type: "numeric", value: 0, label: "Baseline" },
      { type: "numeric", value: 10, label: "Ceiling" },
    ],
    persisted_padding: 0.1,
  });
});

test("public category axes zoom by identity, pan by visible window, and reset", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "640px", height: "420px" });
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(640, 420, 1);
    const pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "category", scale: "band" },
    });
    const axis = chart.add_axis({
      id: "category-nav-x",
      pane: pane.pane_index(),
      dimension: "x",
      scale: "band",
      domain: ["A", "B", "C", "D", "E", "F"],
      ticks: ["A", "B", "C", "D", "E", "F"].map((value) => ({
        type: "category", value, label: value <= "C" ? "First half" : "Second half",
      })),
    });
    chart.add_axis({
      id: "category-nav-y", pane: pane.pane_index(), dimension: "y", scale: "linear", domain: [0, 10],
    });
    const columns = chart.add_series("column", {
      pane: pane.pane_index(), x_axis_id: "category-nav-x", y_axis_id: "category-nav-y",
    });
    columns.set_data(["A", "B", "C", "D", "E", "F"].map((x, index) => ({ x, y: index + 1 })));
    const settle = () => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));

    await settle();
    const before = chart.take_screenshot().toDataURL();
    axis.zoom(2, "C");
    await settle();
    const zoomed = chart.take_screenshot().toDataURL();
    axis.pan(0.34);
    await settle();
    const panned = chart.take_screenshot().toDataURL();
    let rejected = null;
    try {
      axis.zoom(2, "A");
    } catch (error) {
      rejected = error.code;
    }
    await settle();
    const after_rejection = chart.take_screenshot().toDataURL();
    axis.resetView();
    await settle();
    const reset = chart.take_screenshot().toDataURL();
    const accessibility = chart.accessibility();
    accessibility.refresh();
    accessibility.focus(pane.pane_index());
    document.activeElement.dispatchEvent(new KeyboardEvent("keydown", {
      key: "ArrowRight", bubbles: true, cancelable: true,
    }));
    await settle();
    const keyboard_before = chart.take_screenshot().toDataURL();
    document.activeElement.dispatchEvent(new KeyboardEvent("keydown", {
      key: "=", bubbles: true, cancelable: true,
    }));
    await settle();
    const keyboard_after = chart.take_screenshot().toDataURL();
    const duplicate_display_ticks = axis.options().ticks;
    chart.remove();
    host.remove();
    return {
      zoom_changed: zoomed !== before,
      pan_changed: panned !== zoomed,
      rejection_preserved_view: after_rejection === panned,
      reset_restored_frame: reset === before,
      keyboard_zoom_changed: keyboard_after !== keyboard_before,
      rejected,
      duplicate_display_ticks,
    };
  });

  expect(result).toEqual({
    zoom_changed: true,
    pan_changed: true,
    rejection_preserved_view: true,
    reset_restored_frame: true,
    keyboard_zoom_changed: true,
    rejected: "invalid_options",
    duplicate_display_ticks: [
      { type: "category", value: "A", label: "First half" },
      { type: "category", value: "B", label: "First half" },
      { type: "category", value: "C", label: "First half" },
      { type: "category", value: "D", label: "Second half" },
      { type: "category", value: "E", label: "Second half" },
      { type: "category", value: "F", label: "Second half" },
    ],
  });
});

test("general axis view sync crosses the public browser boundary without echoes", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const make = async (categories) => {
      const host = document.createElement("div");
      host.style.cssText = "width:480px;height:300px";
      document.body.appendChild(host);
      const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
      chart.resize(480, 300, 1);
      const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "category", scale: "point" } });
      const axis = chart.add_axis({ id: "x", pane: pane.pane_index(), dimension: "x", scale: "point", domain: categories });
      chart.add_axis({ id: "y", pane: pane.pane_index(), dimension: "y", scale: "linear", domain: [0, 10] });
      const series = chart.add_series("xy_line", { pane: pane.pane_index(), x_axis_id: "x", y_axis_id: "y" });
      series.set_data(categories.map((x, i) => ({ x, y: i + 1 })));
      return { chart, axis, host };
    };
    const source = await make(["A", "B", "C", "D", "E"]);
    const target = await make(["A", "X", "B", "C", "D", "Y", "E"]);
    const before = target.chart.take_screenshot().toDataURL();
    source.axis.zoom(2, "C");
    const events = source.chart.take_sync_events();
    const routed = { ...events[0], source: "source-chart" };
    const applied = target.chart.apply_external_sync_event(routed);
    const duplicate = target.chart.apply_external_sync_event(routed);
    const after = target.chart.take_screenshot().toDataURL();
    const echoes = target.chart.take_sync_events();
    source.axis.reset_view();
    const reset = source.chart.take_sync_events();
    const reset_applied = target.chart.apply_external_sync_event({ ...reset[0], source: "source-chart" });
    const stale = target.chart.apply_external_sync_event(routed);
    const invalid = target.chart.apply_external_sync_event({ ...events[0], source: "source-chart", revision: reset[0].revision + 1, domain: { type: "category", from: "missing", to: "C" } });
    const output = { events, applied, duplicate, changed: before !== after, echoes, reset_applied, stale, invalid };
    for (const item of [source, target]) { item.chart.remove(); item.host.remove(); }
    return output;
  });
  expect(result.events).toHaveLength(1);
  expect(result.events[0]).toMatchObject({ kind: "general_axis_view", axis_id: "x", domain: { type: "category", from: "B", to: "D" } });
  expect(result).toMatchObject({ applied: true, duplicate: false, changed: true, echoes: [], reset_applied: true, stale: false, invalid: false });
});

test("general point crosshair sync uses semantic values across unequal categories and clears the target cursor", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const point = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const make = async (categories, top) => {
      const host = document.createElement("div");
      host.style.cssText = `position:fixed;left:0;top:${top}px;width:640px;height:300px;z-index:10000`;
      document.body.appendChild(host);
      const chart = await create_chart(host, {
        backend: "canvas2d", autoSize: false,
        initialPane: { horizontal_domain: { type: "category", scale: "band" } },
      });
      chart.resize(640, 300, 1);
      chart.add_axis({ id: "x", pane: 0, dimension: "x", scale: "band", domain: categories });
      chart.add_axis({ id: "y", pane: 0, dimension: "y", scale: "linear", domain: [0, 10] });
      const series = chart.add_series("column", { pane: 0, x_axis_id: "x", y_axis_id: "y" });
      series.set_data(categories.map((x, row) => ({ x, y: row + 1 })));
      chart.render();
      return { chart, host, series };
    };
    const source = await make(["A", "B", "C"], 0);
    const target = await make(["A", "X", "B", "C"], 320);
    window.__generalSyncFixture = { source, target, target_before: target.chart.take_screenshot().toDataURL() };
    const geometry = source.chart.panes()[0].get_geometry();
    for (let y = Math.ceil(geometry.top); y < geometry.top + geometry.height; y += 4) {
      for (let x = 0; x < geometry.width; x += 4) {
        const hit = source.chart.general_hit_test(0, x, y);
        if (hit?.series === source.series.id && hit.row === 1) {
          return { x: x + geometry.left, y };
        }
      }
    }
    throw new Error("the source B column has no exact hit");
  });
  await page.mouse.move(point.x, point.y);
  const moved = await page.evaluate(() => {
    const { source, target, target_before } = window.__generalSyncFixture;
    const events = source.chart.take_sync_events();
    const crosshair = events.find((event) => event.kind === "general_crosshair");
    const applied = crosshair === undefined ? false : target.chart.apply_external_sync_event({ ...crosshair, source: "source-chart" });
    return {
      events,
      applied,
      changed: target_before !== target.chart.take_screenshot().toDataURL(),
      echoes: target.chart.take_sync_events(),
    };
  });
  expect(moved.events).toContainEqual(expect.objectContaining({
    kind: "general_crosshair",
    position: expect.objectContaining({ x: { type: "category", value: "B" } }),
  }));
  // The target paints its own index-axis cursor at the synced category.
  expect(moved).toMatchObject({ applied: true, changed: true, echoes: [] });
  await page.mouse.move(700, 650);
  const left = await page.evaluate(() => {
    const { source, target, target_before } = window.__generalSyncFixture;
    const events = source.chart.take_sync_events();
    const clear = events.find((event) => event.kind === "clear_crosshair");
    const applied = clear === undefined ? false : target.chart.apply_external_sync_event({ ...clear, source: "source-chart" });
    const cleared = target.chart.take_screenshot().toDataURL() === target_before;
    for (const item of [source, target]) { item.chart.remove(); item.host.remove(); }
    delete window.__generalSyncFixture;
    return { events, applied, cleared };
  });
  expect(left.events).toContainEqual(expect.objectContaining({ kind: "clear_crosshair" }));
  expect(left.applied).toBe(true);
  expect(left.cleared).toBe(true);
});

test("multiple reversed axes stay aligned through aspect resize, DPR, and font changes", async ({ page }) => {
  const page_errors = [];
  page.on("pageerror", (error) => page_errors.push(error.message));
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:480px;aspect-ratio:2/1;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, {
      backend: "canvas2d",
      autoSize: true,
      initialPane: { horizontal_domain: { type: "continuous", scale: "linear" } },
    });
    const pane = chart.panes()[0];
    const axes = [
      chart.add_axis({ id: "bottom-x", pane: 0, dimension: "x", position: "bottom", scale: "linear", domain: [0, 10], domain_padding: 0.1, title: "Bottom X" }),
      chart.add_axis({ id: "top-x", pane: 0, dimension: "x", position: "top", scale: "linear", domain: [0, 100], reverse: true, title: "Top X" }),
      chart.add_axis({ id: "left-y", pane: 0, dimension: "y", position: "left", scale: "linear", domain: [0, 10], title: "Left Y" }),
      chart.add_axis({ id: "right-y", pane: 0, dimension: "y", position: "right", scale: "linear", domain: [0, 100], reverse: true, title: "Right Y" }),
    ];
    const left = chart.add_series("scatter", {
      pane: 0, x_axis_id: "bottom-x", y_axis_id: "left-y", title: "Left",
    });
    left.set_data([{ id: "left-row", x: 2, y: 2 }]);
    const right = chart.add_series("scatter", {
      pane: 0, x_axis_id: "top-x", y_axis_id: "right-y", title: "Right",
    });
    right.set_data([{ id: "right-row", x: 20, y: 20 }]);

    const wait_for_size = (width, height) => new Promise((resolve, reject) => {
      let frames = 0;
      const poll = () => {
        const rect = host.querySelector("canvas")?.getBoundingClientRect();
        const size = rect === undefined ? [0, 0] : [rect.width, rect.height];
        if (size[0] === width && size[1] === height) resolve(size);
        else if (++frames >= 120) reject(new Error(`chart did not resize to ${width}x${height}`));
        else requestAnimationFrame(poll);
      };
      poll();
    });
    const find_hit = (series) => {
      const geometry = pane.get_geometry();
      for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2; y += 2) {
        for (let x = 0; x < geometry.width; x += 2) {
          const hit = chart.general_hit_test(0, x, y);
          if (hit?.series === series.id) return { hit, x, y, geometry };
        }
      }
      return null;
    };

    await wait_for_size(480, 240);
    const initial = {
      left: find_hit(left)?.hit ?? null,
      right: find_hit(right)?.hit ?? null,
      screenshot: chart.take_screenshot().toDataURL(),
    };
    host.style.width = "220px";
    await wait_for_size(220, 110);
    chart.apply_options({ layout: { fontSize: 16, fontFamily: "serif" } });
    Object.defineProperty(window, "devicePixelRatio", { configurable: true, value: 1.5 });
    window.dispatchEvent(new Event("orientationchange"));
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const resized_hit = find_hit(right);
    let pointer_hit = null;
    chart.subscribe_crosshair_move((params) => {
      if (params.general_hit !== null) pointer_hit = params.general_hit;
    });
    const overlay = host.querySelectorAll("canvas")[3];
    overlay.dispatchEvent(new PointerEvent("pointermove", {
      clientX: resized_hit.geometry.left + resized_hit.x,
      clientY: resized_hit.y,
      pointerId: 1,
      pointerType: "mouse",
      isPrimary: true,
      buttons: 0,
      bubbles: true,
    }));
    await new Promise((resolve) => requestAnimationFrame(resolve));
    const canvas = host.querySelector("canvas");
    const resized = {
      hit: resized_hit.hit,
      pointer_hit,
      css: [canvas.getBoundingClientRect().width, canvas.getBoundingClientRect().height],
      bitmap: [canvas.width, canvas.height],
      screenshot_changed: chart.take_screenshot().toDataURL() !== initial.screenshot,
    };
    axes[3].set_visible(false);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const hidden_axis = {
      visible: axes[3].options().visible,
      right_binding: right.options().y_axis_id,
      hit: find_hit(right)?.hit ?? null,
    };
    const axis_options = axes.map((axis) => axis.options());
    chart.remove();
    host.remove();
    return { initial, resized, hidden_axis, axis_options };
  });

  expect(page_errors).toEqual([]);
  expect(result.initial.left).toMatchObject({ row_id: "left-row" });
  expect(result.initial.right).toMatchObject({ row_id: "right-row" });
  expect(result.resized.hit).toMatchObject({ row_id: "right-row" });
  expect(result.resized.pointer_hit).toMatchObject({ row_id: "right-row" });
  expect(result.resized.css).toEqual([220, 110]);
  expect(result.resized.bitmap).toEqual([330, 165]);
  expect(result.resized.screenshot_changed).toBe(true);
  expect(result.hidden_axis).toMatchObject({
    visible: false,
    right_binding: "right-y",
    hit: { row_id: "right-row" },
  });
  expect(result.axis_options.map(({ position, title, reverse }) => ({ position, title, reverse }))).toEqual([
    { position: "bottom", title: "Bottom X", reverse: false },
    { position: "top", title: "Top X", reverse: true },
    { position: "left", title: "Left Y", reverse: false },
    { position: "right", title: "Right Y", reverse: true },
  ]);
});

test("general auto sizing disables cleanly and survives hidden-container reveal", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, { width: "320px", height: "180px" });
    document.body.appendChild(host);
    const chart = await create_chart(host, {
      backend: "canvas2d",
      autoSize: true,
      initialPane: { horizontal_domain: { type: "continuous", scale: "linear" } },
    });
    const settle = () => new Promise((resolve) => {
      requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(resolve, 20)));
    });
    // The displayed CSS box (`null` while hidden) and the backing store the engine renders into.
    const size = () => {
      const canvas = host.querySelector("canvas");
      const rect = canvas.getBoundingClientRect();
      return {
        css: rect.width < 2 ? null : [rect.width, rect.height],
        bitmap: [canvas.width, canvas.height],
      };
    };
    const device = (width, height) => [
      Math.round(width * window.devicePixelRatio),
      Math.round(height * window.devicePixelRatio),
    ];

    await settle();
    const initial = size();
    chart.resize(222, 111, 1);
    const ignored_manual_resize = size();

    chart.apply_options({ autoSize: false });
    chart.resize(222, 111, 1);
    host.style.width = "500px";
    host.style.height = "300px";
    await settle();
    const disabled = { active: chart.auto_size_active(), size: size() };

    host.style.display = "none";
    chart.apply_options({ autoSize: true });
    await settle();
    const reenabled_hidden = { active: chart.auto_size_active(), size: size() };

    host.style.display = "block";
    await settle();
    const first_reveal = size();
    host.style.display = "none";
    window.dispatchEvent(new Event("orientationchange"));
    await settle();
    const hidden_again = size();
    host.style.display = "block";
    host.style.width = "280px";
    host.style.height = "160px";
    await settle();
    const revealed = size();

    const expected = {
      initial: { css: [320, 180], bitmap: device(320, 180) },
      ignored_manual_resize: { css: [320, 180], bitmap: device(320, 180) },
      disabled: { active: false, size: { css: [222, 111], bitmap: [222, 111] } },
      reenabled_hidden: { active: true, size: { css: null, bitmap: [222, 111] } },
      first_reveal: { css: [500, 300], bitmap: device(500, 300) },
      hidden_again: { css: null, bitmap: device(500, 300) },
      revealed: { css: [280, 160], bitmap: device(280, 160) },
    };
    chart.remove();
    host.remove();
    return { expected, actual: { initial, ignored_manual_resize, disabled, reenabled_hidden, first_reveal, hidden_again, revealed } };
  });

  expect(result.actual).toEqual(result.expected);
});

test("general series rebind and reorder atomically while preserving legend, data, and V2 restore", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:520px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(720, 520, 1);

    const first_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    const x_axis = chart.add_axis({ id: "legend-a-x", pane: first_pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "legend-a-y", pane: first_pane.pane_index(), dimension: "y", scale: "linear" });
    x_axis.applyOptions({ title: "Updated X", reverse: true });
    let rejected_axis_update = null;
    try {
      x_axis.apply_options({ tick_count: 0 });
    } catch (error) {
      rejected_axis_update = error.code;
    }
    const x_axis_options = x_axis.options();
    x_axis.set_visible(false);
    const hidden_axis_visible = x_axis.options().visible;
    x_axis.setVisible(true);
    const revenue = chart.add_series("xy_line", {
      pane: first_pane.pane_index(),
      x_axis_id: "legend-a-x",
      y_axis_id: "legend-a-y",
      title: "Revenue",
      color: "#123456",
    });
    revenue.set_data([{ id: "r", x: 1, y: 2 }]);
    const revenue_id = revenue.id;
    revenue.applyOptions({ title: "Updated revenue", color: "#654321" });
    let rejected_update = null;
    try {
      revenue.apply_options({ color: "not-a-color" });
    } catch (error) {
      rejected_update = error.code;
    }
    const revenue_options = revenue.options();
    const hidden = chart.add_series("scatter", {
      pane: first_pane.pane_index(),
      x_axis_id: "legend-a-x",
      y_axis_id: "legend-a-y",
      title: "Hidden samples",
    });
    hidden.set_data([{ id: "h", x: 1, y: 3 }]);
    hidden.set_visible(false);

    const second_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    chart.add_axis({ id: "legend-b-x", pane: second_pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "legend-b-y", pane: second_pane.pane_index(), dimension: "y", scale: "linear" });
    const margin = chart.add_series("xy_area", {
      pane: second_pane.pane_index(),
      x_axis_id: "legend-b-x",
      y_axis_id: "legend-b-y",
      title: "Margin",
      color: "#abcdef",
    });
    margin.set_data([{ id: "m", x: 1, y: 4 }]);

    const initial_order = chart.general_series_order().map((series) => series.id);
    const reordered_first = chart.set_general_series_order(
      [hidden, revenue],
      first_pane.pane_index(),
    );
    const rejected_order = chart.set_general_series_order([revenue], first_pane.pane_index());
    revenue.apply_options({
      pane: second_pane.pane_index(),
      x_axis_id: "legend-b-x",
      y_axis_id: "legend-b-y",
    });
    revenue.update_data([{ id: "r", x: 1, y: 5 }]);
    const reordered_second = chart.set_general_series_order(
      [margin, revenue],
      second_pane.pane_index(),
    );
    let rejected_rebind = null;
    try {
      revenue.apply_options({ x_axis_id: "missing-axis" });
    } catch (error) {
      rejected_rebind = error.code;
    }
    const final_order = chart.general_series_order().map((series) => series.id);
    const pane_order = chart
      .general_series_order(second_pane.pane_index())
      .map((series) => series.id);

    let invalid_pane = null;
    try {
      chart.general_legend_snapshot(-1);
    } catch (error) {
      invalid_pane = error.code;
    }
    const all = chart.general_legend_snapshot();
    const first_only = chart.general_legend_snapshot(first_pane.pane_index());

    const state = chart.export_state();
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:720px;height:520px";
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(720, 520, 1);
    const restore = restored.import_state(state);
    const restored_legend = restored.general_legend_snapshot();

    hidden.remove();
    const after_remove = chart.general_legend_snapshot();
    const normalize = (snapshot) => snapshot.items.map(({ series, ...item }) => item);
    const output = {
      invalid_pane,
      hidden_axis_visible,
      rejected_axis_update,
      x_axis_options,
      rejected_update,
      rejected_rebind,
      reordered_first,
      reordered_second,
      rejected_order,
      initial_order,
      final_order,
      pane_order,
      series_identity_preserved: revenue.id === revenue_id,
      revenue_data: revenue.data_at(0),
      revenue_options,
      all,
      first_only,
      after_remove,
      restored: normalize(restored_legend),
      before_restore: normalize(all),
      restore_version: restore.schema_version,
    };
    restored.remove();
    restored_host.remove();
    chart.remove();
    host.remove();
    return output;
  });

  expect(result.invalid_pane).toBe("invalid_options");
  expect(result.hidden_axis_visible).toBe(false);
  expect(result.rejected_axis_update).toBe("invalid_options");
  expect(result.x_axis_options).toMatchObject({ title: "Updated X", reverse: true, tick_count: null });
  expect(result.rejected_update).toBe("invalid_options");
  expect(result.rejected_rebind).toBe("invalid_options");
  expect(result.reordered_first).toBe(true);
  expect(result.reordered_second).toBe(true);
  expect(result.rejected_order).toBe(false);
  expect(result.series_identity_preserved).toBe(true);
  expect(result.initial_order).toHaveLength(3);
  expect(result.final_order).toEqual([result.initial_order[1], result.initial_order[2], result.initial_order[0]]);
  expect(result.pane_order).toEqual([result.initial_order[2], result.initial_order[0]]);
  expect(result.revenue_data).toMatchObject({ row_id: "r", value: 5 });
  expect(result.revenue_options).toMatchObject({ title: "Updated revenue", color: "#654321" });
  expect(result.all.items).toMatchObject([
    { pane: 1, kind: "scatter", title: "Hidden samples", color: null, visible: false },
    { pane: 2, kind: "xy_area", title: "Margin", color: "#abcdef", visible: true },
    { pane: 2, kind: "xy_line", title: "Updated revenue", color: "#654321", visible: true },
  ]);
  expect(result.first_only.items).toMatchObject([
    { kind: "scatter", title: "Hidden samples", visible: false },
  ]);
  expect(result.after_remove.items).toMatchObject([
    { kind: "xy_area", title: "Margin" },
    { kind: "xy_line", title: "Updated revenue" },
  ]);
  expect(result.restore_version).toBe(2);
  expect(result.restored).toEqual(result.before_restore);
});

test("general shared tooltips group visible series by the exact horizontal datum", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:520px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(720, 520, 1);
    const pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    chart.add_axis({ id: "shared-x", pane: pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "shared-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });

    const line = chart.add_series("xy_line", {
      pane: pane.pane_index(), x_axis_id: "shared-x", y_axis_id: "shared-y", title: "Line",
    });
    line.set_data([{ id: "line-1", x: 1, y: 10 }, { id: "line-2", x: 2, y: 20 }]);
    const scatter = chart.add_series("scatter", {
      pane: pane.pane_index(), x_axis_id: "shared-x", y_axis_id: "shared-y", title: "Scatter",
    });
    scatter.set_data([
      { id: "scatter-a", x: 1, y: 30 },
      { id: "scatter-b", x: 1, y: 31 },
      { id: "scatter-c", x: 3, y: 32 },
    ]);
    const hidden = chart.add_series("xy_area", {
      pane: pane.pane_index(), x_axis_id: "shared-x", y_axis_id: "shared-y",
      title: "Hidden", visible: false,
    });
    hidden.set_data([{ id: "hidden", x: 1, y: 40 }]);

    let invalid_row = null;
    try {
      chart.general_shared_tooltip(line, -1);
    } catch (error) {
      invalid_row = error.code;
    }
    const snapshot = chart.general_shared_tooltip(line, 0);
    const missing = chart.general_shared_tooltip(line, 99);
    const hidden_anchor = chart.general_shared_tooltip(hidden, 0);
    chart.remove();
    host.remove();
    return { invalid_row, snapshot, missing, hidden_anchor };
  });

  expect(result.invalid_row).toBe("invalid_options");
  expect(result.missing).toBeNull();
  expect(result.hidden_anchor).toBeNull();
  expect(result.snapshot).toMatchObject({ pane: 1, anchor_row: 0 });
  expect(result.snapshot.items).toMatchObject([
    { row: 0, row_id: "line-1", x_label: "1", value: 10, title: "Line" },
    { row: 0, row_id: "scatter-a", x_label: "1", value: 30, title: "Scatter" },
    { row: 1, row_id: "scatter-b", x_label: "1", value: 31, title: "Scatter" },
  ]);
  expect(result.snapshot.items.some((item) => item.title === "Hidden")).toBe(false);
});

test("general brushes retain semantic ranges, select visible rows, reproject, and clear", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:520px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(720, 520, 1);
    const pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    chart.add_axis({
      id: "brush-x", pane: pane.pane_index(), dimension: "x", scale: "linear", domain: [0, 4],
    });
    chart.add_axis({
      id: "brush-y", pane: pane.pane_index(), dimension: "y", scale: "linear", domain: [0, 100],
    });
    const line = chart.add_series("xy_line", {
      pane: pane.pane_index(), x_axis_id: "brush-x", y_axis_id: "brush-y", title: "Visible",
    });
    line.set_data([
      { id: "zero", x: 0, y: 10 },
      { id: "one", x: 1, y: 20 },
      { id: "two", x: 2, y: 30 },
      { id: "three", x: 3, y: 40 },
      { id: "four", x: 4, y: 50 },
    ]);
    const hidden = chart.add_series("scatter", {
      pane: pane.pane_index(), x_axis_id: "brush-x", y_axis_id: "brush-y", visible: false,
    });
    hidden.set_data([{ id: "hidden", x: 2, y: 90 }]);
    chart.resize(720, 520, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));

    const geometry = pane.get_geometry();
    const first = chart.set_general_brush("brush-x", geometry.width * 0.25, geometry.width * 0.75);
    const screenshot = chart.take_screenshot().toDataURL().length;
    chart.axis("brush-x").zoom(2, 2);
    const after_zoom = chart.general_brush_snapshot();
    chart.clear_general_brush();
    const cleared = chart.general_brush_snapshot();
    chart.remove();
    host.remove();
    return { first, after_zoom, cleared, screenshot };
  });

  expect(result.first).toMatchObject({
    pane: 1,
    axis_id: "brush-x",
    dimension: "x",
    range: { type: "numeric", from: 1, to: 3 },
  });
  expect(result.first.items.map((item) => item.row_id)).toEqual(["one", "two", "three"]);
  expect(result.after_zoom.range).toEqual(result.first.range);
  expect(result.after_zoom.items.map((item) => item.row_id)).toEqual(["one", "two", "three"]);
  expect(result.cleared).toBeNull();
  expect(result.screenshot).toBeGreaterThan(1000);
});

test("general brush pointer drag is routed by the engine and survives resize", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const drag = await page.evaluate(async () => {
    const { create_chart, create_general_brush_controls } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:480px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, {
      backend: "canvas2d", autoSize: false,
      initialPane: { horizontal_domain: { type: "category", scale: "band" } },
    });
    chart.resize(720, 480, 1);
    chart.add_axis({ id: "brush-x", pane: 0, dimension: "x", scale: "band" });
    chart.add_axis({ id: "brush-y", pane: 0, dimension: "y", scale: "linear" });
    const series = chart.add_series("column", {
      pane: 0, x_axis_id: "brush-x", y_axis_id: "brush-y",
    });
    series.set_data([{ x: "A", y: 1 }, { x: "B", y: 2 }, { x: "C", y: 3 }, { x: "D", y: 4 }]);
    chart.render();
    const controls_host = document.createElement("div");
    controls_host.style.cssText = "position:fixed;left:0;top:490px;z-index:10000";
    document.body.appendChild(controls_host);
    const controls = create_general_brush_controls(chart, controls_host, { axis: "brush-x" });
    window.__brushInputFixture = { chart, host, controls, controls_host };
    const geometry = chart.panes()[0].get_geometry();
    return {
      from: { x: geometry.left + geometry.width * 0.2, y: geometry.top + geometry.height * 0.5 },
      to: { x: geometry.left + geometry.width * 0.8, y: geometry.top + geometry.height * 0.5 },
    };
  });
  const controls = page.getByRole("group", { name: "Chart range brush" });
  await expect(controls.locator("output")).toHaveText("No range selected");
  await controls.getByRole("button", { name: "Select all" }).click();
  await expect(controls.locator("output")).toContainText("A – D");
  await controls.getByRole("button", { name: "Start +" }).focus();
  await page.keyboard.press("Space");
  await expect(controls.locator("output")).toContainText("B – D");
  await page.mouse.move(drag.from.x, drag.from.y);
  await page.mouse.down();
  await page.mouse.move(drag.to.x, drag.to.y, { steps: 4 });
  await page.mouse.up();
  await expect(controls.locator("output")).toContainText("A – D");
  await page.evaluate(async () => {
    const { create_general_brush_controls } = await import("/dist/aeris_charts_financial.js");
    const fixture = window.__brushInputFixture;
    fixture.controls.detach();
    fixture.controls = create_general_brush_controls(fixture.chart, fixture.controls_host, {
      axis: "brush-x", locale: "es-ES", label: "Filtro de rango",
      labels: { select_all: "Todo", clear: "Borrar", no_range: "Sin selección" },
    });
  });
  const localized = page.getByRole("group", { name: "Filtro de rango" });
  await expect(localized).toHaveAttribute("lang", "es-ES");
  await localized.getByRole("button", { name: "Borrar" }).click();
  await expect(localized.locator("output")).toHaveText("Sin selección");
  await localized.getByRole("button", { name: "Todo" }).click();
  await expect(localized.locator("output")).toContainText("A – D");
  const result = await page.evaluate(() => {
    const { chart, host, controls, controls_host } = window.__brushInputFixture;
    const before = chart.general_brush_snapshot();
    chart.resize(640, 420, 1);
    const after = chart.general_brush_snapshot();
    controls.detach();
    chart.remove();
    host.remove();
    controls_host.remove();
    return { before, after };
  });
  expect(result.before?.range.type).toBe("category");
  expect(result.before?.items.length).toBeGreaterThan(0);
  expect(result.after?.range).toEqual(result.before?.range);
});

test("general brush single-touch drag stays with the chart", async ({ browser, browserName }) => {
  test.skip(browserName !== "chromium", "Chromium CDP sends deterministic touch drag samples");
  const context = await browser.newContext({ viewport: { width: 900, height: 700 }, hasTouch: true });
  const page = await context.newPage();
  try {
    await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
    const drag = await page.evaluate(async () => {
      const { create_chart } = await import("/dist/aeris_charts_financial.js");
      const host = document.createElement("div");
      host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:480px;z-index:10000";
      document.body.appendChild(host);
      const chart = await create_chart(host, {
        backend: "canvas2d", autoSize: false,
        initialPane: { horizontal_domain: { type: "category", scale: "band" } },
      });
      chart.resize(720, 480, 1);
      chart.add_axis({ id: "x", pane: 0, dimension: "x", scale: "band" });
      chart.add_axis({ id: "y", pane: 0, dimension: "y", scale: "linear" });
      const series = chart.add_series("column", { pane: 0, x_axis_id: "x", y_axis_id: "y" });
      series.set_data([{ x: "A", y: 1 }, { x: "B", y: 2 }, { x: "C", y: 3 }, { x: "D", y: 4 }]);
      chart.render();
      chart.set_general_brush_input_axis("x");
      window.__touchBrushChart = chart;
      const geometry = chart.panes()[0].get_geometry();
      return {
        from: { x: geometry.left + geometry.width * 0.2, y: geometry.top + geometry.height * 0.5 },
        to: { x: geometry.left + geometry.width * 0.8, y: geometry.top + geometry.height * 0.5 },
      };
    });
    const cdp = await context.newCDPSession(page);
    const touch = (type, point) => cdp.send("Input.dispatchTouchEvent", {
      type,
      touchPoints: point === null ? [] : [{ id: 1, x: point.x, y: point.y, radiusX: 1, radiusY: 1 }],
    });
    await touch("touchStart", drag.from);
    await touch("touchMove", drag.to);
    await touch("touchEnd", null);
    const snapshot = await page.evaluate(() => window.__touchBrushChart.general_brush_snapshot());
    expect(snapshot?.range).toEqual({ type: "category", from: "A", to: "D" });
    expect(snapshot?.items.length).toBeGreaterThan(0);
  } finally {
    await context.close();
  }
});

test("general reference lines, dots, and regions survive lifecycle and V2 restore", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:760px;height:640px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(760, 640, 1);

    const pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    chart.add_axis({ id: "reference-x", pane: pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "reference-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
    const line = chart.add_general_reference({
      kind: "line",
      pane: pane.pane_index(),
      axis_id: "reference-x",
      value: 10,
      color: "#112233",
      line_width: 2,
      extend_domain: true,
    });
    const dot = chart.add_general_reference({
      kind: "dot",
      pane: pane.pane_index(),
      x_axis_id: "reference-x",
      y_axis_id: "reference-y",
      x: 4,
      y: 6,
      color: "#445566",
      radius: 5,
      extend_domain: true,
    });
    const region = chart.add_general_reference({
      kind: "region",
      pane: pane.pane_index(),
      x_axis_id: "reference-x",
      y_axis_id: "reference-y",
      x_from: 2,
      x_to: 8,
      y_from: 2,
      y_to: 8,
      fill_color: "rgba(10,20,30,0.25)",
      extend_domain: true,
    });

    const temporal_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "temporal" },
    });
    chart.add_axis({
      id: "reference-time",
      pane: temporal_pane.pane_index(),
      dimension: "x",
      scale: "temporal",
    });
    const temporal = chart.add_general_reference({
      kind: "line",
      pane: temporal_pane.pane_index(),
      axis_id: "reference-time",
      value: new Date(1_700_000_000_000),
      extend_domain: true,
    });

    chart.resize(760, 640, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const before = chart.general_references().map((reference) => ({
      id: reference.id,
      options: reference.options(),
    }));
    const pane_only = chart.general_references(pane.pane_index()).map((reference) => reference.id);
    const axis_blocked = chart.remove_axis("reference-x");
    const screenshot = chart.take_screenshot().toDataURL().length;

    const state = chart.export_state();
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:760px;height:640px";
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(760, 640, 1);
    const restore = restored.import_state(state);
    const restored_options = restored.general_references().map((reference) => reference.options());

    const removed = dot.remove();
    let stale = null;
    try {
      dot.options();
    } catch (error) {
      stale = error.code;
    }
    const after_remove = chart.general_references().map((reference) => reference.id);
    const output = {
      before,
      pane_only,
      axis_blocked,
      restored_options,
      restore_version: restore.schema_version,
      removed,
      stale,
      after_remove,
      ids: { line: line.id, dot: dot.id, region: region.id, temporal: temporal.id },
      screenshot,
    };
    restored.remove();
    restored_host.remove();
    chart.remove();
    host.remove();
    return output;
  });

  expect(result.before.map((entry) => entry.id)).toEqual([
    result.ids.line,
    result.ids.dot,
    result.ids.region,
    result.ids.temporal,
  ]);
  expect(result.before[0].options).toMatchObject({
    kind: "line", pane: 1, axis_id: "reference-x", value: 10, extend_domain: true,
  });
  expect(result.before[1].options).toMatchObject({
    kind: "dot", pane: 1, x: 4, y: 6, radius: 5,
  });
  expect(result.before[2].options).toMatchObject({
    kind: "region", pane: 1, x_from: 2, x_to: 8, y_from: 2, y_to: 8,
  });
  expect(result.before[3].options).toMatchObject({
    kind: "line", pane: 2, axis_id: "reference-time", value: 1_700_000_000_000,
  });
  expect(result.pane_only).toEqual([result.ids.line, result.ids.dot, result.ids.region]);
  expect(result.axis_blocked).toBe(false);
  expect(result.restore_version).toBe(2);
  expect(result.restored_options).toEqual(result.before.map((entry) => entry.options));
  expect(result.removed).toBe(true);
  expect(result.stale).toBe("stale_handle");
  expect(result.after_remove).toEqual([result.ids.line, result.ids.region, result.ids.temporal]);
  expect(result.screenshot).toBeGreaterThan(1000);
});

test("category area, line, and columns compose on shared axes", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:640px;height:400px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(640, 400, 1);
    const pane = chart.add_pane({ preserve_empty: true,
      horizontal_domain: { type: "category", scale: "band" } });
    const index = pane.pane_index();
    chart.add_axis({ id: "compose-x", pane: index, dimension: "x", scale: "band" });
    chart.add_axis({ id: "compose-y", pane: index, dimension: "y", scale: "linear" });
    const options = { pane: index, x_axis_id: "compose-x", y_axis_id: "compose-y" };
    const area = chart.add_series("xy_area", options);
    const line = chart.add_series("xy_line", options);
    const bars = chart.add_series("column", options);
    for (const series of [area, line, bars]) {
      series.set_data([{ id: "a", x: "A", y: 4 }, { id: "b", x: "B", y: 6 }]);
    }
    const ranges = chart.add_series("range_bar", options);
    ranges.set_data([{ id: "range-a", x: "A", low: 1, high: 2 }]);
    const band = chart.add_series("range_area", options);
    band.set_data([{ id: "band-a", x: "A", low: 2, high: 3 },
      { id: "band-b", x: "B", low: 3, high: 4 }]);
    const boxes = chart.add_series("box_plot", options);
    boxes.set_data([{ id: "box-b", x: "B", min: 1, q1: 2, median: 3, q3: 4, max: 5 }]);
    const errors = chart.add_series("error_bar", options);
    errors.set_data([{ id: "error-a", x: "A", y: 3, y_low: 2, y_high: 4 }]);
    chart.resize(640, 400, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const kinds = pane.get_series().map((series) => series.kind);
    const saved_kinds = chart.export_state().series.map((series) => series.kind);
    let bar_hit = false;
    const geometry = pane.get_geometry();
    for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2 && !bar_hit; y += 3) {
      for (let x = 0; x < geometry.width; x += 3) {
        if (chart.general_hit_test(index, x, y)?.series === bars.id) { bar_hit = true; break; }
      }
    }
    bars.set_visible(false);
    const hidden = pane.get_series().map((series) => series.options().visible);
    const screenshot = chart.take_screenshot().toDataURL().length;
    chart.remove();
    host.remove();
    return { kinds, saved_kinds, bar_hit, hidden, screenshot };
  });
  expect(result.kinds).toEqual(["xy_area", "xy_line", "column", "range_bar", "range_area", "box_plot", "error_bar"]);
  expect(result.saved_kinds.slice(-7)).toEqual(["XyArea", "XyLine", "Column", "RangeBar", "RangeArea", "BoxPlot", "ErrorBar"]);
  expect(result.bar_hit).toBe(true);
  expect(result.hidden).toEqual([true, true, false, true, true, true, true]);
  expect(result.screenshot).toBeGreaterThan(1000);
});

test("continuous line, scatter, bubble, error, and heatmap share numeric axes", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:640px;height:400px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(640, 400, 1);
    const pane = chart.add_pane({ preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" } });
    const index = pane.pane_index();
    chart.add_axis({ id: "numeric-compose-x", pane: index, dimension: "x", scale: "linear" });
    chart.add_axis({ id: "numeric-compose-y", pane: index, dimension: "y", scale: "linear" });
    const options = { pane: index, x_axis_id: "numeric-compose-x", y_axis_id: "numeric-compose-y" };
    const line = chart.add_series("xy_line", options);
    line.set_data([{ id: "l1", x: 1, y: 2 }, { id: "l2", x: 2, y: 3 }]);
    const scatter = chart.add_series("scatter", options);
    scatter.set_data([{ id: "s", x: 1.5, y: 2.5 }]);
    const bubble = chart.add_series("bubble", options);
    bubble.set_data([{ id: "b", x: 2, y: 2, size: 36 }]);
    const error = chart.add_series("error_bar", options);
    error.set_data([{ id: "e", x: 1, y: 3, x_low: 0.8, x_high: 1.2, y_low: 2.5, y_high: 3.5 }]);
    const heatmap = chart.add_series("heatmap_grid", options);
    heatmap.set_data([{ id: "h1", x: 1, y: 1, value: 5 }, { id: "h2", x: 2, y: 1, value: 10 }]);
    chart.resize(640, 400, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const kinds = pane.get_series().map((series) => series.kind);
    const saved_kinds = chart.export_state().series.map((series) => series.kind);
    const screenshot = chart.take_screenshot().toDataURL().length;
    chart.remove();
    host.remove();
    return { kinds, saved_kinds, screenshot };
  });
  expect(result.kinds).toEqual(["xy_line", "scatter", "bubble", "error_bar", "heatmap_grid"]);
  expect(result.saved_kinds.slice(-5)).toEqual(["XyLine", "Scatter", "Bubble", "ErrorBar", "HeatmapGrid"]);
  expect(result.screenshot).toBeGreaterThan(1000);
});

test("general columns group and stack through the browser API and V2 persistence", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:640px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(720, 640, 1);

    const grouped_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "category", scale: "band" },
    });
    chart.add_axis({ id: "grouped-x", pane: grouped_pane.pane_index(), dimension: "x", scale: "band" });
    chart.add_axis({ id: "grouped-y", pane: grouped_pane.pane_index(), dimension: "y", scale: "linear" });
    const grouped_a = chart.add_series("column", {
      pane: grouped_pane.pane_index(), x_axis_id: "grouped-x", y_axis_id: "grouped-y",
      group_id: "sales", title: "North", bar_gap: 8, bar_max_width: 20, bar_corner_radius: 4,
    });
    const grouped_b = chart.add_series("column", {
      pane: grouped_pane.pane_index(), x_axis_id: "grouped-x", y_axis_id: "grouped-y",
      group_id: "sales", title: "South", bar_gap: 8, bar_max_width: 20, bar_corner_radius: 4,
    });
    grouped_a.set_data([{ id: "north-jan", x: "Jan", y: 10 }, { id: "north-feb", x: "Feb", y: 14 }]);
    grouped_b.set_data([{ id: "south-jan", x: "Jan", y: 18 }, { id: "south-feb", x: "Feb", y: 7 }]);

    const stacked_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "category", scale: "band" },
    });
    chart.add_axis({ id: "stacked-x", pane: stacked_pane.pane_index(), dimension: "x", scale: "band" });
    chart.add_axis({ id: "stacked-y", pane: stacked_pane.pane_index(), dimension: "y", scale: "linear" });
    const stacked_a = chart.add_series("column", {
      pane: stacked_pane.pane_index(), x_axis_id: "stacked-x", y_axis_id: "stacked-y",
      group_id: "totals", stack_id: "combined", stack_mode: "normal", title: "Base", bar_corner_radius: 6,
    });
    const stacked_b = chart.add_series("column", {
      pane: stacked_pane.pane_index(), x_axis_id: "stacked-x", y_axis_id: "stacked-y",
      group_id: "totals", stack_id: "combined", stack_mode: "normal", title: "Top", bar_corner_radius: 6,
    });
    stacked_a.set_data([{ id: "base-up", x: "Up", y: 10 }, { id: "base-down", x: "Down", y: -4 }]);
    stacked_b.set_data([{ id: "top-up", x: "Up", y: 5 }, { id: "top-down", x: "Down", y: -2 }]);

    let invalid_stack_mode = null;
    try {
      chart.add_series("column", {
        pane: grouped_pane.pane_index(), x_axis_id: "grouped-x", y_axis_id: "grouped-y",
        stack_id: "bad", stack_mode: "invalid",
      });
    } catch (error) {
      invalid_stack_mode = error.code;
    }
    let invalid_bar_gap = null;
    try {
      grouped_a.apply_options({ bar_gap: -1 });
    } catch (error) {
      invalid_bar_gap = error.code;
    }
    let invalid_bar_corner_radius = null;
    try {
      stacked_b.apply_options({ bar_corner_radius: -1 });
    } catch (error) {
      invalid_bar_corner_radius = error.code;
    }

    chart.resize(720, 640, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));

    const scan_hits = (pane, seriesIds) => {
      const found = new Map();
      const geometry = pane.get_geometry();
      for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2 && found.size < seriesIds.length; y += 2) {
        for (let x = 0; x < geometry.width; x += 2) {
          const hit = chart.general_hit_test(pane.pane_index(), x, y);
          if (hit && seriesIds.includes(hit.series) && !found.has(hit.series)) found.set(hit.series, hit);
        }
      }
      return Array.from(found.values());
    };
    const grouped_hits = scan_hits(grouped_pane, [grouped_a.id, grouped_b.id]);
    const stacked_hits = scan_hits(stacked_pane, [stacked_a.id, stacked_b.id]);
    const stack_reordered = chart.set_general_series_order([stacked_b, stacked_a], stacked_pane.pane_index());
    const stack_order = chart.general_series_order(stacked_pane.pane_index()).map((series) => series.options().title);

    const state = chart.export_state();
    const persisted_columns = state.series.filter((series) => series.kind === "Column");
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:720px;height:640px";
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(720, 640, 1);
    const restore_result = restored.import_state(state);
    const restored_columns = restored.panes()
      .flatMap((pane) => pane.get_series())
      .filter((series) => series.kind === "column").length;
    const restored_stack_order = restored.general_series_order(stacked_pane.pane_index()).map((series) => series.options().title);

    const snapshot = {
      invalid_stack_mode,
      invalid_bar_gap,
      invalid_bar_corner_radius,
      grouped_width: grouped_a.options().bar_max_width,
      grouped_gap: grouped_a.options().bar_gap,
      grouped_hits,
      stacked_hits,
      stack_reordered,
      stack_order,
      restored_stack_order,
      persisted_columns: persisted_columns.map(({ group_id, stack_id, stack_mode, bar_gap, bar_max_width, bar_corner_radius }) => ({ group_id, stack_id, stack_mode, bar_gap, bar_max_width, bar_corner_radius })),
      restored_columns,
      restore_version: restore_result.schema_version,
      grouped_values: [grouped_a.data_at(0)?.value, grouped_b.data_at(0)?.value],
      stacked_values: [stacked_a.data_at(0)?.value, stacked_b.data_at(0)?.value],
    };
    restored.remove();
    restored_host.remove();
    chart.remove();
    host.remove();
    return snapshot;
  });

  expect(result.invalid_stack_mode).toBe("invalid_options");
  expect(result.invalid_bar_gap).toBe("invalid_options");
  expect(result.invalid_bar_corner_radius).toBe("invalid_options");
  expect([result.grouped_gap, result.grouped_width]).toEqual([8, 20]);
  expect(result.grouped_hits).toHaveLength(2);
  expect(new Set(result.grouped_hits.map((hit) => hit.series)).size).toBe(2);
  expect(result.stacked_hits).toHaveLength(2);
  expect(result.stack_reordered).toBe(true);
  expect(result.stack_order).toEqual(["Top", "Base"]);
  expect(result.restored_stack_order).toEqual(["Top", "Base"]);
  expect(new Set(result.stacked_hits.map((hit) => hit.series)).size).toBe(2);
  expect(result.grouped_values).toEqual([10, 18]);
  expect(result.stacked_values).toEqual([10, 5]);
  expect(result.persisted_columns).toEqual([
    { group_id: "sales", stack_id: null, stack_mode: "Normal", bar_gap: 8, bar_max_width: 20, bar_corner_radius: 4 },
    { group_id: "sales", stack_id: null, stack_mode: "Normal", bar_gap: 8, bar_max_width: 20, bar_corner_radius: 4 },
    { group_id: "totals", stack_id: "combined", stack_mode: "Normal", bar_gap: 0, bar_max_width: null, bar_corner_radius: 6 },
    { group_id: "totals", stack_id: "combined", stack_mode: "Normal", bar_gap: 0, bar_max_width: null, bar_corner_radius: 6 },
  ]);
  expect(result.restore_version).toBe(2);
  expect(result.restored_columns).toBe(4);
});

test("cumulative signed stacks round-trip through browser options and V2 state", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:640px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(720, 640, 1);
    const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "category", scale: "band" } });
    chart.add_axis({ id: "cum-x", pane: pane.pane_index(), dimension: "x", scale: "band" });
    chart.add_axis({ id: "cum-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
    const options = {
      pane: pane.pane_index(), x_axis_id: "cum-x", y_axis_id: "cum-y",
      stack_id: "signed", stack_mode: "cumulative", bar_corner_radius: 4,
    };
    const first = chart.add_series("column", { ...options, title: "First" });
    const second = chart.add_series("column", { ...options, title: "Second" });
    first.set_data([{ x: "A", y: 10 }, { x: "B", y: -3 }]);
    second.set_data([{ x: "A", y: -15 }, { x: "B", y: 5 }]);
    chart.resize(720, 640, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const geometry = pane.get_geometry();
    let second_hit = false;
    for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2 && !second_hit; y += 3) {
      for (let x = 0; x < geometry.width && !second_hit; x += 3) {
        second_hit = chart.general_hit_test(pane.pane_index(), x, y)?.series === second.id;
      }
    }
    const state = chart.export_state();
    const serialized = state.series.filter((series) => series.stack_id === "signed").map((series) => series.stack_mode);
    const restore_host = document.createElement("div");
    restore_host.style.cssText = "position:fixed;left:-10000px;top:0;width:720px;height:640px";
    document.body.appendChild(restore_host);
    const restored = await create_chart(restore_host, { backend: "canvas2d", autoSize: false });
    restored.resize(720, 640, 1);
    restored.import_state(state);
    const round_trip = restored.export_state().series.filter((series) => series.stack_id === "signed").map((series) => series.stack_mode);
    const result = { second_hit, option: second.options().stack_mode, serialized, round_trip };
    restored.remove();
    chart.remove();
    restore_host.remove();
    host.remove();
    return result;
  });

  expect(result).toEqual({
    second_hit: true,
    option: "cumulative",
    serialized: ["Cumulative", "Cumulative"],
    round_trip: ["Cumulative", "Cumulative"],
  });
});

test("silhouette stacks center signed area totals and survive V2 restore", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:640px;height:400px";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(640, 400, 1);
    const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "continuous", scale: "linear" } });
    chart.add_axis({ id: "sil-x", pane: pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "sil-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
    const options = {
      pane: pane.pane_index(), x_axis_id: "sil-x", y_axis_id: "sil-y",
      stack_id: "centered", stack_mode: "silhouette",
    };
    const first = chart.add_series("xy_area", { ...options, title: "Silhouette first" });
    const second = chart.add_series("xy_area", { ...options, title: "Silhouette second" });
    first.set_data([{ x: 0, y: 10 }, { x: 1, y: -3 }]);
    second.set_data([{ x: 0, y: -15 }, { x: 1, y: 5 }]);
    const state = chart.export_state();
    const serialized = state.series.filter((series) => series.stack_id === "centered").map((series) => series.stack_mode);
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:640px;height:400px";
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(640, 400, 1);
    restored.import_state(state);
    const round_trip = restored.export_state().series.filter((series) => series.stack_id === "centered").map((series) => series.stack_mode);
    const result = { option: second.options().stack_mode, serialized, round_trip };
    restored.remove();
    chart.remove();
    restored_host.remove();
    host.remove();
    return result;
  });
  expect(result).toEqual({
    option: "silhouette",
    serialized: ["Silhouette", "Silhouette"],
    round_trip: ["Silhouette", "Silhouette"],
  });
});

test("wiggle stacks change area geometry and survive V2 restore", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:640px;height:400px";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(640, 400, 1);
    const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "continuous", scale: "linear" } });
    chart.add_axis({ id: "wig-x", pane: pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "wig-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
    const options = { pane: pane.pane_index(), x_axis_id: "wig-x", y_axis_id: "wig-y",
      stack_id: "stream", stack_mode: "wiggle" };
    const first = chart.add_series("xy_area", { ...options, title: "First" });
    const second = chart.add_series("xy_area", { ...options, title: "Second" });
    first.set_data([{ x: 0, y: 2 }, { x: 1, y: 4 }]);
    second.set_data([{ x: 0, y: 2 }, { x: 1, y: 2 }]);
    const wiggle = chart.take_screenshot().toDataURL();
    const state = chart.export_state();
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:640px;height:400px";
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(640, 400, 1);
    restored.import_state(state);
    const round_trip = restored.export_state().series.filter((series) => series.stack_id === "stream").map((series) => series.stack_mode);
    chart.remove_series(second);
    chart.remove_series(first);
    const cumulative_options = { ...options, stack_mode: "cumulative" };
    const base = chart.add_series("xy_area", { ...cumulative_options, title: "First" });
    const top = chart.add_series("xy_area", { ...cumulative_options, title: "Second" });
    base.set_data([{ x: 0, y: 2 }, { x: 1, y: 4 }]);
    top.set_data([{ x: 0, y: 2 }, { x: 1, y: 2 }]);
    const changed = wiggle !== chart.take_screenshot().toDataURL();
    const result = { option: restored.export_state().series.find((series) => series.stack_id === "stream")?.stack_mode,
      round_trip, changed };
    restored.remove(); chart.remove(); restored_host.remove(); host.remove();
    return result;
  });
  expect(result).toEqual({ option: "Wiggle", round_trip: ["Wiggle", "Wiggle"], changed: true });
});

test("custom area gradient validates and round-trips through browser options", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:640px;height:400px";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(640, 400, 1);
    const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "continuous", scale: "linear" } });
    chart.add_axis({ id: "gradient-x", pane: pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "gradient-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
    const area = chart.add_series("xy_area", {
      pane: pane.pane_index(), x_axis_id: "gradient-x", y_axis_id: "gradient-y",
      title: "Gradient area", fill_opacity: 0.5, fill_gradient: ["#ff000080", "#0000ff"],
    });
    area.set_data([{ x: 0, y: 1 }, { x: 1, y: 2 }]);
    const stacked = chart.add_series("xy_area", {
      pane: pane.pane_index(), x_axis_id: "gradient-x", y_axis_id: "gradient-y",
      title: "Gradient stack", stack_id: "gradient-stack", fill_opacity: 0.5,
      fill_gradient: ["#00ff00", "#000000"],
    });
    stacked.set_data([{ x: 0, y: 0.5 }, { x: 1, y: 1.5 }]);
    const range = chart.add_series("range_area", {
      pane: pane.pane_index(), x_axis_id: "gradient-x", y_axis_id: "gradient-y",
      title: "Gradient range", fill_opacity: 0.5,
      fill_gradient: ["#ffff00", "#000000"],
    });
    range.set_data([{ x: 0, low: 0.25, high: 1.25 }, { x: 1, low: 0.5, high: 2.5 }]);
    let invalid = null;
    try {
      area.apply_options({ fill_gradient: ["bad-color", "#0000ff"] });
    } catch (error) {
      invalid = error.code;
    }
    const option = area.options().fill_gradient;
    const state = chart.export_state();
    const serialized = state.series
      .filter((series) => series.title.startsWith("Gradient "))
      .map((series) => series.fill_gradient);
    const restore_host = document.createElement("div");
    restore_host.style.cssText = "position:fixed;left:-10000px;top:0;width:640px;height:400px";
    document.body.appendChild(restore_host);
    const restored = await create_chart(restore_host, { backend: "canvas2d", autoSize: false });
    restored.resize(640, 400, 1);
    restored.import_state(state);
    const round_trip = restored.export_state().series
      .filter((series) => series.title.startsWith("Gradient "))
      .map((series) => series.fill_gradient);
    restored.remove();
    chart.remove();
    restore_host.remove();
    host.remove();
    return { invalid, option, serialized, round_trip };
  });
  expect(result).toEqual({
    invalid: "invalid_options",
    option: ["#ff000080", "#0000ff"],
    serialized: [["#ff000080", "#0000ff"], ["#00ff00", "#000000"], ["#ffff00", "#000000"]],
    round_trip: [["#ff000080", "#0000ff"], ["#00ff00", "#000000"], ["#ffff00", "#000000"]],
  });
});

test("bar gradients render and persist across both orientations and range bars", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const results = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const output = [];
    for (const kind of ["column", "horizontal_bar", "range_bar"]) {
      const horizontal = kind === "horizontal_bar";
      const host = document.createElement("div");
      Object.assign(host.style, { width: "640px", height: "360px" });
      document.body.appendChild(host);
      const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
      try {
        const pane = chart.add_pane({
          preserve_empty: true,
          horizontal_domain: horizontal
            ? { type: "continuous", scale: "linear" }
            : { type: "category", scale: "band" },
        });
        chart.add_axis({ id: "bar-gradient-x", pane: pane.pane_index(), dimension: "x", scale: horizontal ? "linear" : "band" });
        chart.add_axis({ id: "bar-gradient-y", pane: pane.pane_index(), dimension: "y", scale: horizontal ? "band" : "linear" });
        const bars = chart.add_series(kind, {
          pane: pane.pane_index(), x_axis_id: "bar-gradient-x", y_axis_id: "bar-gradient-y",
          title: "Gradient bar",
          bar_corner_radius: kind === "range_bar" ? 0 : 5,
        });
        bars.set_data(kind === "range_bar"
          ? [{ x: "A", low: 1, high: 5 }, { x: "B", low: 2, high: 4 }]
          : [{ x: "A", y: 5 }, { x: "B", y: 3 }]);
        const solid = chart.take_screenshot().toDataURL();
        bars.apply_options({ fill_gradient: ["#ff0000", "#0000ff"] });
        const gradient = chart.take_screenshot().toDataURL();
        output.push({
          kind,
          changed: gradient !== solid,
          option: bars.options().fill_gradient,
          persisted: chart.export_state().series.find((series) => series.title === "Gradient bar")?.fill_gradient,
        });
      } finally {
        chart.remove();
        host.remove();
      }
    }
    return output;
  });
  for (const result of results) {
    expect(result.changed, result.kind).toBe(true);
    expect(result.option).toEqual(["#ff0000", "#0000ff"]);
    expect(result.persisted).toEqual(["#ff0000", "#0000ff"]);
  }
});

test("positive stack mode omits negative bars and survives V2 restore", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:640px;height:400px";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(640, 400, 1);
    const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "category", scale: "band" } });
    chart.add_axis({ id: "positive-x", pane: pane.pane_index(), dimension: "x", scale: "band" });
    chart.add_axis({ id: "positive-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
    const add = (title, up, down) => {
      const series = chart.add_series("column", {
        pane: pane.pane_index(), x_axis_id: "positive-x", y_axis_id: "positive-y",
        stack_id: "positive", stack_mode: "positive", title,
      });
      series.set_data([{ id: `${title}-up`, x: "Up", y: up }, { id: `${title}-down`, x: "Down", y: down }]);
      return series;
    };
    const a = add("A", 10, -4);
    const b = add("B", 5, -2);
    chart.resize(640, 400, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const hits = new Map();
    const geometry = pane.get_geometry();
    for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2; y += 2) {
      for (let x = 0; x < geometry.width; x += 2) {
        const hit = chart.general_hit_test(pane.pane_index(), x, y);
        if (hit) hits.set(`${hit.series}:${hit.row}`, hit);
      }
    }
    const state = chart.export_state();
    const restored_host = document.createElement("div");
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(640, 400, 1);
    restored.import_state(state);
    const snapshot = {
      hits: [...hits.values()].map(({ series, row }) => ({ series, row })),
      values: [a.data_at(1)?.value, b.data_at(1)?.value],
      modes: state.series.map((series) => series.stack_mode),
      restored_modes: restored.panes().flatMap((entry) => entry.get_series())
        .filter((series) => series.kind === "column")
        .map((series) => series.options().stack_mode),
    };
    restored.remove();
    restored_host.remove();
    chart.remove();
    host.remove();
    return snapshot;
  });
  expect(result.hits).toHaveLength(2);
  expect(result.hits.every(({ row }) => row === 0)).toBe(true);
  expect(result.values).toEqual([-4, -2]);
  expect(result.modes).toEqual(["Positive", "Positive"]);
  expect(result.restored_modes).toEqual(["positive", "positive"]);
});

test("horizontal bars use category Y axes with stacking, hits, typed updates, and V2 restore", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:520px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(720, 520, 1);

    const pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    chart.add_axis({ id: "hbar-x", pane: pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "hbar-y", pane: pane.pane_index(), dimension: "y", scale: "band" });
    const base = chart.add_series("horizontal_bar", {
      pane: pane.pane_index(),
      x_axis_id: "hbar-x",
      y_axis_id: "hbar-y",
      group_id: "totals",
      stack_id: "combined",
      stack_mode: "normal",
      title: "Base",
    });
    const top = chart.add_series("horizontal_bar", {
      pane: pane.pane_index(),
      x_axis_id: "hbar-x",
      y_axis_id: "hbar-y",
      group_id: "totals",
      stack_id: "combined",
      stack_mode: "normal",
      title: "Top",
    });
    base.set_data([
      { id: "base-up", x: "Up", y: 10 },
      { id: "base-down", x: "Down", y: -4 },
    ]);
    top.set_data_typed({
      ids: ["top-up", "top-down"],
      categories: ["Up", "Down"],
      category_indices: new Uint32Array([0, 1]),
      y: new Float64Array([5, -2]),
    });
    top.update_data_typed({
      ids: ["top-up"],
      categories: ["Up"],
      category_indices: new Uint32Array([0]),
      y: new Float64Array([6]),
    });

    chart.resize(720, 520, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const found = new Map();
    const geometry = pane.get_geometry();
    for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2 && found.size < 2; y += 2) {
      for (let x = 0; x < geometry.width; x += 2) {
        const hit = chart.general_hit_test(pane.pane_index(), x, y);
        if (hit && [base.id, top.id].includes(hit.series) && !found.has(hit.series)) {
          found.set(hit.series, hit);
        }
      }
    }

    const state = chart.export_state();
    const persisted = state.series
      .filter((series) => series.kind === "HorizontalBar")
      .map(({ group_id, stack_id, stack_mode }) => ({ group_id, stack_id, stack_mode }));
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:720px;height:520px";
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(720, 520, 1);
    const restore = restored.import_state(state);
    const restored_bars = restored.panes()
      .flatMap((candidate) => candidate.get_series())
      .filter((series) => series.kind === "horizontal_bar").length;
    const output = {
      hits: Array.from(found.values()),
      persisted,
      restore_version: restore.schema_version,
      restored_bars,
      base_values: base.accessibility_snapshot(0, 10).items.map((item) => item.value),
      top_values: top.accessibility_snapshot(0, 10).items.map((item) => item.value),
      screenshot: chart.take_screenshot().toDataURL().length,
    };
    restored.remove();
    restored_host.remove();
    chart.remove();
    host.remove();
    return output;
  });

  expect(result.hits).toHaveLength(2);
  expect(new Set(result.hits.map((hit) => hit.series)).size).toBe(2);
  expect(result.persisted).toEqual([
    { group_id: "totals", stack_id: "combined", stack_mode: "Normal" },
    { group_id: "totals", stack_id: "combined", stack_mode: "Normal" },
  ]);
  expect(result.restore_version).toBe(2);
  expect(result.restored_bars).toBe(2);
  expect(result.base_values).toEqual([10, -4]);
  expect(result.top_values).toEqual([6, -2]);
  expect(result.screenshot).toBeGreaterThan(1000);
});

test("xy_area percent stacks through browser hits and V2 persistence", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:560px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(720, 560, 1);

    const pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "category", scale: "point" },
    });
    chart.add_axis({ id: "area-stack-x", pane: pane.pane_index(), dimension: "x", scale: "point" });
    chart.add_axis({ id: "area-stack-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
    const base = chart.add_series("xy_area", {
      pane: pane.pane_index(),
      x_axis_id: "area-stack-x",
      y_axis_id: "area-stack-y",
      stack_id: "share",
      stack_mode: "percent",
      title: "Base",
    });
    const top = chart.add_series("xy_area", {
      pane: pane.pane_index(),
      x_axis_id: "area-stack-x",
      y_axis_id: "area-stack-y",
      stack_id: "share",
      stack_mode: "percent",
      title: "Top",
    });
    base.set_data([
      { id: "base-a", x: "A", y: 1 },
      { id: "base-b", x: "B", y: -3 },
      { id: "base-c", x: "C", y: 2 },
    ]);
    top.set_data([
      { id: "top-a", x: "A", y: 3 },
      { id: "top-b", x: "B", y: -1 },
      { id: "top-c", x: "C", y: 2 },
    ]);

    let invalid_group = null;
    try {
      chart.add_series("xy_area", {
        pane: pane.pane_index(),
        x_axis_id: "area-stack-x",
        y_axis_id: "area-stack-y",
        group_id: "not-for-area",
      });
    } catch (error) {
      invalid_group = error.code;
    }

    chart.resize(720, 560, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const found = new Map();
    const geometry = pane.get_geometry();
    for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2 && found.size < 2; y += 2) {
      for (let x = 0; x < geometry.width; x += 2) {
        const hit = chart.general_hit_test(pane.pane_index(), x, y);
        if (hit && [base.id, top.id].includes(hit.series) && !found.has(hit.series)) {
          found.set(hit.series, hit);
        }
      }
    }

    const state = chart.export_state();
    const persisted = state.series
      .filter((series) => series.kind === "XyArea")
      .map(({ stack_id, stack_mode }) => ({ stack_id, stack_mode }));
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:720px;height:560px";
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(720, 560, 1);
    const restore = restored.import_state(state);
    const restored_areas = restored.panes()
      .flatMap((candidate) => candidate.get_series())
      .filter((series) => series.kind === "xy_area").length;
    const output = {
      invalid_group,
      hits: Array.from(found.values()),
      persisted,
      restore_version: restore.schema_version,
      restored_areas,
      base_values: base.accessibility_snapshot(0, 10).items.map((item) => item.value),
      top_values: top.accessibility_snapshot(0, 10).items.map((item) => item.value),
      screenshot: chart.take_screenshot().toDataURL().length,
    };
    restored.remove();
    restored_host.remove();
    chart.remove();
    host.remove();
    return output;
  });

  expect(result.invalid_group).toBe("invalid_options");
  expect(result.hits).toHaveLength(2);
  expect(new Set(result.hits.map((hit) => hit.series)).size).toBe(2);
  expect(result.persisted).toEqual([
    { stack_id: "share", stack_mode: "Percent" },
    { stack_id: "share", stack_mode: "Percent" },
  ]);
  expect(result.restore_version).toBe(2);
  expect(result.restored_areas).toBe(2);
  expect(result.base_values).toEqual([1, -3, 2]);
  expect(result.top_values).toEqual([3, -1, 2]);
  expect(result.screenshot).toBeGreaterThan(1000);
});

test("horizontal bars resolve the same plot, ink and exact hits regardless of resize order or autoSize", async ({ page }, testInfo) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const results = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const cases = [];
    window.__hbar_cleanup = [];
    const raf = () => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    for (const [index, order] of ["after", "before", "auto"].entries()) {
      const host = document.createElement("div");
      host.style.cssText = `position:fixed;left:${10 + index * 425}px;top:0;width:356px;height:330px;background:white;z-index:10000`;
      document.body.appendChild(host);
      const chart = await create_chart(host, {
        backend: "canvas2d", autoSize: order === "auto",
        initialPane: { horizontal_domain: { type: "continuous", scale: "linear" } },
      });
      window.__hbar_cleanup.push({ chart, host });
      if (order === "before") chart.resize(356, 330, 1);
      chart.add_axis({ id: "x", pane: 0, dimension: "x", scale: "linear", title: "horizontal_bar" });
      chart.add_axis({ id: "y", pane: 0, dimension: "y", scale: "band" });
      const series = chart.add_series("horizontal_bar", {
        pane: 0, x_axis_id: "x", y_axis_id: "y", color: "#e41a1c",
      });
      series.set_data([
        { id: "a", x: "Jan", y: 6 },
        { id: "b", x: "Feb", y: -3 },
        { id: "c", x: "Mar", y: 4 },
      ]);
      if (order === "after") chart.resize(356, 330, 1);
      await raf();
      const plot = chart.panes()[0].get_geometry();
      const canvas = chart.take_screenshot();
      const pixels = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data;
      const dpr = canvas.width / 356;
      const bounds = [Infinity, -Infinity, Infinity, -Infinity];
      let point = null;
      for (let y = Math.ceil(plot.top + 5); y < Math.floor(plot.top + plot.height - 5); y++) {
        for (let x = Math.ceil(plot.left + 5); x < Math.floor(plot.left + plot.width - 5); x++) {
          const p = (Math.floor(y * dpr) * canvas.width + Math.floor(x * dpr)) * 4;
          if (pixels[p] > pixels[p + 1] + 70 && pixels[p] > pixels[p + 2] + 70) {
            bounds[0] = Math.min(bounds[0], x);
            bounds[1] = Math.max(bounds[1], x);
            bounds[2] = Math.min(bounds[2], y);
            bounds[3] = Math.max(bounds[3], y);
            point ??= [x, y];
          }
        }
      }
      cases.push({
        order,
        plot: [plot.left, plot.top, plot.width, plot.height],
        ink_bounds: bounds,
        hit: point && chart.general_hit_test(0, point[0] - plot.left + 10, point[1] + 2),
      });
    }
    return cases;
  });
  const image = await page.screenshot({ clip: { x: 0, y: 0, width: 1280, height: 330 } });
  await testInfo.attach("horizontal-bar-layout-orders.png", { body: image, contentType: "image/png" });
  expect(results[0].ink_bounds[0]).toBeLessThan(Infinity);
  for (const result of results) {
    expect(result.plot, result.order).toEqual(results[0].plot);
    result.ink_bounds.forEach((edge, index) => {
      expect(Math.abs(edge - results[0].ink_bounds[index]), `${result.order} ink edge ${index}`).toBeLessThanOrEqual(2);
    });
    expect(result.hit, result.order).toMatchObject({ row_id: expect.any(String) });
    expect(result.hit.row_id, result.order).toBe(results[0].hit.row_id);
  }
  await page.evaluate(() => { for (const { chart, host } of window.__hbar_cleanup) { chart.remove(); host.remove(); } });
});

test("bubble size data drives marks, hits, updates, accessibility, and V2 restore", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:520px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(720, 520, 1);

    const pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    chart.add_axis({ id: "bubble-x", pane: pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "bubble-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
    const bubble = chart.add_series("bubble", {
      pane: pane.pane_index(),
      x_axis_id: "bubble-x",
      y_axis_id: "bubble-y",
      title: "Population",
      color: "#336699",
      data_labels: true,
    });
    bubble.set_data([
      { id: "small", x: 1, y: 1, size: 4 },
      { id: "large", x: 2, y: 2, size: 100 },
      { id: "zero", x: 3, y: 3, size: 0 },
      { id: "missing", x: 4, y: 4, size: null },
    ]);

    let negative_size_rejection = null;
    try {
      bubble.update_data([{ id: "large", x: 2, y: 2, size: -1 }]);
    } catch (error) {
      negative_size_rejection = error.code;
    }
    const after_rejection = bubble.data_at(1);

    bubble.update_data_typed({
      ids: ["large", "new"],
      x: new Float64Array([2.5, 5]),
      y: new Float64Array([2.5, 5]),
      size: new Float64Array([144, 25]),
    });
    chart.resize(720, 520, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));

    let hit = null;
    const geometry = pane.get_geometry();
    for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2 && hit === null; y += 2) {
      for (let x = 0; x < geometry.width; x += 2) {
        const candidate = chart.general_hit_test(pane.pane_index(), x, y);
        if (candidate?.series === bubble.id) {
          hit = candidate;
          break;
        }
      }
    }

    const before_restore = bubble.accessibility_snapshot(0, 10);
    const state = chart.export_state();
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:720px;height:520px";
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(720, 520, 1);
    const restore_result = restored.import_state(state);
    const restored_bubble = restored.panes()
      .flatMap((candidate) => candidate.get_series())
      .find((series) => series.kind === "bubble");
    const restored_snapshot = restored_bubble?.accessibility_snapshot(0, 10) ?? null;

    const snapshot = {
      negative_size_rejection,
      after_rejection,
      before_restore,
      restored_snapshot,
      restored_kind: restored_bubble?.kind ?? null,
      restore_version: restore_result.schema_version,
      hit,
      screenshot: chart.take_screenshot().toDataURL().length,
    };
    restored.remove();
    restored_host.remove();
    chart.remove();
    host.remove();
    return snapshot;
  });

  expect(result.negative_size_rejection).toBe("invalid_data");
  expect(result.after_rejection).toMatchObject({ row_id: "large", value: 2, size: 100 });
  expect(result.before_restore.items).toMatchObject([
    { row_id: "small", size: 4 },
    { row_id: "large", x_label: "2.5", value: 2.5, size: 144 },
    { row_id: "zero", size: 0 },
    { row_id: "missing", size: null },
    { row_id: "new", x_label: "5", value: 5, size: 25 },
  ]);
  expect(result.hit).toMatchObject({ series: expect.any(Number), row_id: expect.anything() });
  expect(result.restore_version).toBe(2);
  expect(result.restored_kind).toBe("bubble");
  expect(result.restored_snapshot).toEqual(result.before_restore);
  expect(result.screenshot).toBeGreaterThan(1000);
});

test("error bars preserve independent XY bounds through browser updates and restore", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:520px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(720, 520, 1);
    const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "continuous", scale: "linear" } });
    chart.add_axis({ id: "error-x", pane: pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "error-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
    const errors = chart.add_series("error_bar", {
      pane: pane.pane_index(), x_axis_id: "error-x", y_axis_id: "error-y", title: "Uncertainty",
    });
    errors.set_data([
      { id: "full", x: 10, y: 20, x_low: 8, x_high: 13, y_low: 15, y_high: 26 },
      { id: "one-sided", x: 20, y: 30, x_high: 25, y_low: 24 },
      { id: "missing", x: 30, y: null, x_low: -1000, y_high: 2000 },
    ]);
    let invalid_range = null;
    try {
      errors.update_data([{ id: "full", x: 10, y: 20, x_low: 11 }]);
    } catch (error) {
      invalid_range = error.code;
    }
    const after_invalid = errors.data_at(0);
    errors.update_data_typed({
      ids: ["one-sided", "new"],
      x: new Float64Array([21, 40]), y: new Float64Array([31, 45]),
      x_low: new Float64Array([0, 38]), x_low_valid: new Uint8Array([0, 1]),
      x_high: new Float64Array([27, 42]),
      y_low: new Float64Array([25, 40]),
      y_high: new Float64Array([0, 49]), y_high_valid: new Uint8Array([0, 1]),
    }, { max_rows: 4 });
    chart.resize(720, 520, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const before_restore = errors.accessibility_snapshot(0, 10);
    let hit = null;
    const geometry = pane.get_geometry();
    for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2 && hit === null; y += 2) {
      for (let x = 0; x < geometry.width; x += 2) {
        const candidate = chart.general_hit_test(pane.pane_index(), x, y);
        if (candidate?.series === errors.id) { hit = candidate; break; }
      }
    }
    const state = chart.export_state();
    errors.update_data([{ id: "tail", x: 50, y: 55, x_low: 48, y_high: 60 }], { max_rows: 3 });
    const retained = errors.accessibility_snapshot(0, 10);
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:720px;height:520px";
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(720, 520, 1);
    const restore_result = restored.import_state(state);
    const restored_errors = restored.panes().flatMap((candidate) => candidate.get_series())
      .find((series) => series.kind === "error_bar");
    const snapshot = {
      invalid_range, after_invalid, before_restore, retained,
      restored_snapshot: restored_errors?.accessibility_snapshot(0, 10) ?? null,
      restored_kind: restored_errors?.kind ?? null,
      restore_version: restore_result.schema_version,
      hit,
      screenshot: chart.take_screenshot().toDataURL().length,
    };
    restored.remove(); restored_host.remove(); chart.remove(); host.remove();
    return snapshot;
  });

  expect(result.invalid_range).toBe("invalid_data");
  expect(result.after_invalid).toMatchObject({ row_id: "full", x_low: 8, x_high: 13, low: 15, high: 26 });
  expect(result.before_restore.items).toMatchObject([
    { row_id: "full", x_low: 8, x_high: 13, low: 15, high: 26 },
    { row_id: "one-sided", x_low: null, x_high: 27, low: 25, high: null },
    { row_id: "missing", value: null },
    { row_id: "new", x_low: 38, x_high: 42, low: 40, high: 49 },
  ]);
  expect(result.hit).toMatchObject({ series: expect.any(Number), row_id: expect.anything() });
  expect(result.restore_version).toBe(2);
  expect(result.retained.items.map((item) => item.row_id)).toEqual(["missing", "new", "tail"]);
  expect(result.retained.items[1]).toMatchObject({ x_low: 38, x_high: 42, low: 40, high: 49 });
  expect(result.restored_kind).toBe("error_bar");
  expect(result.restored_snapshot).toEqual(result.before_restore);
  expect(result.screenshot).toBeGreaterThan(1000);
});

test("category error bars use band and point centers with Y-only bounds", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:760px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(720, 760, 1);
    const created = [];
    for (const scale of ["band", "point"]) {
      const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "category", scale } });
      chart.add_axis({ id: `${scale}-x`, pane: pane.pane_index(), dimension: "x", scale });
      chart.add_axis({ id: `${scale}-y`, pane: pane.pane_index(), dimension: "y", scale: "linear" });
      const series = chart.add_series("error_bar", {
        pane: pane.pane_index(), x_axis_id: `${scale}-x`, y_axis_id: `${scale}-y`, title: `${scale} errors`,
      });
      if (scale === "band") {
        series.set_data([
          { id: "q1", x: "Q1", y: 20, y_low: 15, y_high: 26 },
          { id: "q2", x: "Q2", y: 30, y_low: 24 },
          { id: "gap", x: "Q3", y: null, y_low: -1000, y_high: 2000 },
        ]);
      } else {
        series.set_data_typed({
          ids: ["jan", "feb"], categories: ["Jan", "Feb"], category_indices: new Uint32Array([0, 1]),
          y: new Float64Array([10, 12]),
          y_low: new Float64Array([8, 0]), y_low_valid: new Uint8Array([1, 0]),
          y_high: new Float64Array([13, 15]),
        });
      }
      created.push({ pane, series });
    }
    let invalid = null;
    try { created[0].series.update_data([{ id: "q1", x: "Q1", y: 20, y_low: 21 }]); }
    catch (error) { invalid = error.code; }
    let invalid_x_bound = null;
    try { created[0].series.update_data([{ id: "q1", x: "Q1", y: 20, x_low: 1 }]); }
    catch (error) { invalid_x_bound = error.code; }
    const after_invalid = created[0].series.data_at(0);
    created[1].series.update_data_typed({
      ids: ["feb", "mar"], categories: ["Feb", "Mar"], category_indices: new Uint32Array([0, 1]),
      y: new Float64Array([14, 16]),
      y_low: new Float64Array([11, 13]),
      y_high: new Float64Array([0, 19]), y_high_valid: new Uint8Array([0, 1]),
    }, { max_rows: 2 });
    chart.resize(720, 760, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const snapshots = created.map(({ series }) => series.accessibility_snapshot(0, 10));
    let hit = null;
    const geometry = created[0].pane.get_geometry();
    for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2 && hit === null; y += 2) {
      for (let x = 0; x < geometry.width; x += 2) {
        const candidate = chart.general_hit_test(created[0].pane.pane_index(), x, y);
        if (candidate?.series === created[0].series.id) { hit = candidate; break; }
      }
    }
    const state = chart.export_state();
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:720px;height:760px";
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(720, 760, 1);
    const restore = restored.import_state(state);
    const restored_snapshots = restored.panes().flatMap((pane) => pane.get_series())
      .filter((series) => series.kind === "error_bar").map((series) => series.accessibility_snapshot(0, 10));
    const output = { invalid, invalid_x_bound, after_invalid, snapshots, restored_snapshots, restore_version: restore.schema_version, hit, screenshot: chart.take_screenshot().toDataURL().length };
    restored.remove(); restored_host.remove(); chart.remove(); host.remove();
    return output;
  });

  expect(result.invalid).toBe("invalid_data");
  expect(result.invalid_x_bound).toBe("invalid_data");
  expect(result.after_invalid).toMatchObject({ row_id: "q1", low: 15, high: 26, x_low: null });
  expect(result.snapshots[0].items).toMatchObject([
    { row_id: "q1", x_label: "Q1", value: 20, low: 15, high: 26, x_low: null },
    { row_id: "q2", x_label: "Q2", value: 30, low: 24, high: null },
    { row_id: "gap", value: null },
  ]);
  expect(result.snapshots[1].items).toMatchObject([
    { row_id: "feb", x_label: "Feb", value: 14, low: 11, high: null },
    { row_id: "mar", x_label: "Mar", value: 16, low: 13, high: 19 },
  ]);
  expect(result.hit).toMatchObject({ series: expect.any(Number), row_id: expect.anything() });
  expect(result.restore_version).toBe(2);
  expect(result.restored_snapshots).toEqual(result.snapshots);
  expect(result.screenshot).toBeGreaterThan(1000);
});

test("box plots preserve five-number summaries through updates, hits, accessibility, and V2 restore", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:520px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(720, 520, 1);
    const pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "category", scale: "band" },
    });
    chart.add_axis({ id: "box-x", pane: pane.pane_index(), dimension: "x", scale: "band" });
    chart.add_axis({ id: "box-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
    const boxes = chart.add_series("box_plot", {
      pane: pane.pane_index(),
      x_axis_id: "box-x",
      y_axis_id: "box-y",
      title: "Distribution",
      color: "#345678",
      box_fill_color: "#112233",
      box_median_color: "#ff00ff",
      line_width: 3,
    });
    boxes.set_data([
      { id: "north", x: "North", min: 5, q1: 10, median: 15, q3: 20, max: 28 },
      { id: "south", x: "South", min: 12, q1: 18, median: 24, q3: 30, max: 40, label: "South spread" },
      { id: "missing", x: "Missing", min: -1000, q1: -500, median: null, q3: 500, max: 1000 },
    ]);

    let invalid_order = null;
    try {
      boxes.update_data([
        { id: "north", x: "North", min: 5, q1: 17, median: 15, q3: 20, max: 28 },
      ]);
    } catch (error) {
      invalid_order = error.code;
    }
    const after_invalid = boxes.data_at(0);
    let invalid_style = null;
    try {
      boxes.apply_options({ box_fill_color: "invalid" });
    } catch (error) {
      invalid_style = error.code;
    }

    boxes.update_data_typed({
      ids: ["south", "east"],
      categories: ["South", "East"],
      category_indices: new Uint32Array([0, 1]),
      min: new Float64Array([14, 7]),
      q1: new Float64Array([19, 11]),
      median: new Float64Array([25, 16]),
      q3: new Float64Array([31, 22]),
      max: new Float64Array([42, 29]),
    }, { max_rows: 3 });

    chart.resize(720, 520, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const before_restore = boxes.accessibility_snapshot(0, 10);
    const south = boxes.data_at(0);
    const missing = boxes.data_at(1);
    let hit = null;
    const geometry = pane.get_geometry();
    for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2 && hit === null; y += 2) {
      for (let x = 0; x < geometry.width; x += 2) {
        const candidate = chart.general_hit_test(pane.pane_index(), x, y);
        if (candidate?.series === boxes.id) {
          hit = candidate;
          break;
        }
      }
    }

    const state = chart.export_state();
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:720px;height:520px";
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(720, 520, 1);
    const restore = restored.import_state(state);
    const restored_boxes = restored.panes()
      .flatMap((candidate) => candidate.get_series())
      .find((series) => series.kind === "box_plot");
    const restored_snapshot = restored_boxes?.accessibility_snapshot(0, 10) ?? null;
    const persisted_boxes = state.series.find((series) => series.kind === "BoxPlot");
    const output = {
      invalid_order,
      invalid_style,
      persisted_style: persisted_boxes
        ? [persisted_boxes.box_fill_color, persisted_boxes.box_median_color, persisted_boxes.line_width] : null,
      restored_style: [restored_boxes?.options().box_fill_color,
        restored_boxes?.options().box_median_color, restored_boxes?.options().line_width],
      after_invalid,
      south,
      missing,
      before_restore,
      restored_snapshot,
      restored_kind: restored_boxes?.kind ?? null,
      restore_version: restore.schema_version,
      hit,
      screenshot: chart.take_screenshot().toDataURL().length,
    };
    restored.remove();
    restored_host.remove();
    chart.remove();
    host.remove();
    return output;
  });

  expect(result.invalid_order).toBe("invalid_data");
  expect(result.invalid_style).toBe("invalid_options");
  expect(result.persisted_style).toEqual(["#112233", "#ff00ff", 3]);
  expect(result.restored_style).toEqual(["#112233", "#ff00ff", 3]);
  expect(result.after_invalid).toMatchObject({
    row_id: "north", low: 5, q1: 10, value: 15, q3: 20, high: 28, x_low: null, x_high: null,
  });
  expect(result.before_restore.items).toMatchObject([
    { row_id: "south", x_label: "South", low: 14, q1: 19, value: 25, q3: 31, high: 42 },
    { row_id: "missing", x_label: "Missing", value: null, q1: -500, q3: 500 },
    { row_id: "east", x_label: "East", low: 7, q1: 11, value: 16, q3: 22, high: 29 },
  ]);
  expect(result.south).toMatchObject({
    row_id: "south", low: 14, q1: 19, value: 25, q3: 31, high: 42,
  });
  expect(result.missing).toMatchObject({ row_id: "missing", value: null, q1: -500, q3: 500 });
  expect(result.hit).toMatchObject({ series: expect.any(Number), row_id: expect.anything() });
  expect(result.restore_version).toBe(2);
  expect(result.restored_kind).toBe("box_plot");
  expect(result.restored_snapshot).toEqual(result.before_restore);
  expect(result.screenshot).toBeGreaterThan(1000);
});

test("heatmap grids preserve X/Y categories through typed updates, hits, accessibility, and V2 restore", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:520px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(720, 520, 1);
    const pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "category", scale: "band" },
    });
    chart.add_axis({ id: "heat-x", pane: pane.pane_index(), dimension: "x", scale: "band" });
    chart.add_axis({ id: "heat-y", pane: pane.pane_index(), dimension: "y", scale: "band" });
    const heatmap = chart.add_series("heatmap_grid", {
      pane: pane.pane_index(),
      x_axis_id: "heat-x",
      y_axis_id: "heat-y",
      title: "Regional heat",
      color: "#336699",
      heatmap_value_domain: [0, 100],
      heatmap_low_color: "#0000ff",
      heatmap_high_color: "#ff0000",
    });
    heatmap.set_data([
      { id: "jan-north", x: "Jan", y: "North", value: 10 },
      { id: "jan-south", x: "Jan", y: "South", value: 30, label: "South January" },
      { id: "feb-north", x: "Feb", y: "North", value: 50 },
      { id: "feb-south", x: "Feb", y: "South", value: null },
    ]);

    let invalid_index = null;
    try {
      heatmap.update_data_typed({
        ids: ["jan-north"],
        x_categories: ["Jan"],
        x_category_indices: new Uint32Array([0]),
        y_categories: ["North"],
        y_category_indices: new Uint32Array([9]),
        value: new Float64Array([11]),
      });
    } catch (error) {
      invalid_index = error.code;
    }
    const after_invalid = heatmap.data_at(0);
    let invalid_domain = null;
    try {
      heatmap.apply_options({ heatmap_value_domain: [100, 0] });
    } catch (error) {
      invalid_domain = error.code;
    }

    heatmap.update_data_typed({
      ids: ["jan-south", "mar-west"],
      x_categories: ["Jan", "Mar"],
      x_category_indices: new Uint32Array([0, 1]),
      y_categories: ["South", "West"],
      y_category_indices: new Uint32Array([0, 1]),
      value: new Float64Array([35, 70]),
    }, { max_rows: 4 });

    chart.resize(720, 520, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const before_restore = heatmap.accessibility_snapshot(0, 10);
    let hit = null;
    const geometry = pane.get_geometry();
    for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2 && hit === null; y += 2) {
      for (let x = 0; x < geometry.width; x += 2) {
        const candidate = chart.general_hit_test(pane.pane_index(), x, y);
        if (candidate?.series === heatmap.id) {
          hit = candidate;
          break;
        }
      }
    }

    const state = chart.export_state();
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:720px;height:520px";
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(720, 520, 1);
    const restore = restored.import_state(state);
    const restored_heatmap = restored.panes()
      .flatMap((candidate) => candidate.get_series())
      .find((series) => series.kind === "heatmap_grid");
    const restored_snapshot = restored_heatmap?.accessibility_snapshot(0, 10) ?? null;
    const persisted_heatmap = state.series.find((series) => series.kind === "HeatmapGrid");
    const output = {
      invalid_index,
      invalid_domain,
      domain: heatmap.options().heatmap_value_domain,
      persisted_domain: persisted_heatmap?.heatmap_value_domain,
      restored_domain: restored_heatmap?.options().heatmap_value_domain,
      persisted_colors: persisted_heatmap
        ? [persisted_heatmap.heatmap_low_color, persisted_heatmap.heatmap_high_color] : null,
      restored_colors: [restored_heatmap?.options().heatmap_low_color,
        restored_heatmap?.options().heatmap_high_color],
      after_invalid,
      before_restore,
      restored_snapshot,
      restored_kind: restored_heatmap?.kind ?? null,
      restore_version: restore.schema_version,
      hit,
      screenshot: chart.take_screenshot().toDataURL().length,
    };
    restored.remove();
    restored_host.remove();
    chart.remove();
    host.remove();
    return output;
  });

  expect(result.invalid_index).toBe("invalid_data");
  expect(result.invalid_domain).toBe("invalid_options");
  expect(result.domain).toEqual([0, 100]);
  expect(result.persisted_domain).toEqual([0, 100]);
  expect(result.restored_domain).toEqual([0, 100]);
  expect(result.persisted_colors).toEqual(["#0000ff", "#ff0000"]);
  expect(result.restored_colors).toEqual(["#0000ff", "#ff0000"]);
  expect(result.after_invalid).toMatchObject({
    row_id: "jan-north", x_label: "Jan", y_label: "North", value: 10,
  });
  expect(result.before_restore.items).toMatchObject([
    { row_id: "jan-south", x_label: "Jan", y_label: "South", value: 35 },
    { row_id: "feb-north", x_label: "Feb", y_label: "North", value: 50 },
    { row_id: "feb-south", x_label: "Feb", y_label: "South", value: null },
    { row_id: "mar-west", x_label: "Mar", y_label: "West", value: 70 },
  ]);
  expect(result.hit).toMatchObject({ series: expect.any(Number), row_id: expect.anything() });
  expect(result.restore_version).toBe(2);
  expect(result.restored_kind).toBe("heatmap_grid");
  expect(result.restored_snapshot).toEqual(result.before_restore);
  expect(result.screenshot).toBeGreaterThan(1000);
});

test("numeric and temporal heatmap grids preserve coordinates through typed updates, hits, and V2 restore", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:760px;height:720px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(760, 720, 1);

    const numeric_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    chart.add_axis({ id: "numeric-heat-x", pane: numeric_pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "numeric-heat-y", pane: numeric_pane.pane_index(), dimension: "y", scale: "linear" });
    const numeric = chart.add_series("heatmap_grid", {
      pane: numeric_pane.pane_index(),
      x_axis_id: "numeric-heat-x",
      y_axis_id: "numeric-heat-y",
      title: "Numeric heat",
    });
    numeric.set_data([
      { id: "n00", x: 0, y: 10, value: 1 },
      { id: "n01", x: 0, y: 20, value: 2 },
      { id: "n10", x: 10, y: 10, value: 3 },
      { id: "n11", x: 10, y: 20, value: null },
    ]);
    let invalid_numeric = null;
    try {
      numeric.update_data_typed({
        ids: ["n00"],
        x: new Float64Array([0]),
        y_coordinate: new Float64Array([10, 20]),
        value: new Float64Array([5]),
      });
    } catch (error) {
      invalid_numeric = error.code;
    }
    numeric.update_data_typed({
      ids: ["n00"],
      x: new Float64Array([0]),
      y_coordinate: new Float64Array([10]),
      value: new Float64Array([11]),
    });

    const temporal_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "temporal" },
    });
    chart.add_axis({ id: "temporal-heat-x", pane: temporal_pane.pane_index(), dimension: "x", scale: "temporal" });
    chart.add_axis({ id: "temporal-heat-y", pane: temporal_pane.pane_index(), dimension: "y", scale: "linear" });
    const temporal = chart.add_series("heatmap_grid", {
      pane: temporal_pane.pane_index(),
      x_axis_id: "temporal-heat-x",
      y_axis_id: "temporal-heat-y",
      title: "Temporal heat",
    });
    temporal.set_data([
      { id: "t00", x: new Date(1_700_000_000_000), y: 5, value: 10 },
      { id: "t01", x: 1_700_000_000_000, y: 15, value: 20 },
      { id: "t10", x: new Date(1_700_000_060_000), y: 5, value: 30 },
      { id: "t11", x: 1_700_000_060_000, y: 15, value: 40 },
    ]);
    temporal.update_data_typed({
      ids: ["t11"],
      x_epoch_ms: new Float64Array([1_700_000_060_000]),
      y_coordinate: new Float64Array([15]),
      value: new Float64Array([44]),
    });

    chart.resize(760, 720, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const snapshots = [numeric.accessibility_snapshot(0, 10), temporal.accessibility_snapshot(0, 10)];
    const findHit = (pane, series) => {
      const geometry = pane.get_geometry();
      for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2; y += 2) {
        for (let x = 0; x < geometry.width; x += 2) {
          const hit = chart.general_hit_test(pane.pane_index(), x, y);
          if (hit?.series === series.id) return hit;
        }
      }
      return null;
    };
    const hits = [findHit(numeric_pane, numeric), findHit(temporal_pane, temporal)];

    const state = chart.export_state();
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:760px;height:720px";
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(760, 720, 1);
    const restore = restored.import_state(state);
    const restored_heatmaps = restored.panes()
      .flatMap((candidate) => candidate.get_series())
      .filter((series) => series.kind === "heatmap_grid");
    const restored_snapshots = restored_heatmaps.map((series) => series.accessibility_snapshot(0, 10));
    const output = {
      invalid_numeric,
      numeric_first: numeric.data_at(0),
      temporal_last: temporal.data_at(3),
      snapshots,
      restored_snapshots,
      restore_version: restore.schema_version,
      hits,
      screenshot: chart.take_screenshot().toDataURL().length,
    };
    restored.remove();
    restored_host.remove();
    chart.remove();
    host.remove();
    return output;
  });

  expect(result.invalid_numeric).toBe("invalid_data");
  expect(result.numeric_first).toMatchObject({ row_id: "n00", x_label: "0", y_label: "10", value: 11 });
  expect(result.temporal_last).toMatchObject({
    row_id: "t11", x_label: "1700000060000", y_label: "15", value: 44,
  });
  expect(result.snapshots[0].items).toMatchObject([
    { row_id: "n00", x_label: "0", y_label: "10", value: 11 },
    { row_id: "n01", x_label: "0", y_label: "20", value: 2 },
    { row_id: "n10", x_label: "10", y_label: "10", value: 3 },
    { row_id: "n11", x_label: "10", y_label: "20", value: null },
  ]);
  expect(result.snapshots[1].items[3]).toMatchObject({
    row_id: "t11", x_label: "1700000060000", y_label: "15", value: 44,
  });
  expect(result.hits[0]).toMatchObject({ series: expect.any(Number), row_id: expect.anything() });
  expect(result.hits[1]).toMatchObject({ series: expect.any(Number), row_id: expect.anything() });
  expect(result.restore_version).toBe(2);
  expect(result.restored_snapshots).toEqual(result.snapshots);
  expect(result.screenshot).toBeGreaterThan(1000);
});

test("temporal error bars preserve Date and epoch-millisecond XY bounds", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:520px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(720, 520, 1);
    const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "temporal" } });
    chart.add_axis({ id: "temporal-error-x", pane: pane.pane_index(), dimension: "x", scale: "temporal" });
    chart.add_axis({ id: "temporal-error-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
    const errors = chart.add_series("error_bar", {
      pane: pane.pane_index(), x_axis_id: "temporal-error-x", y_axis_id: "temporal-error-y", title: "Timed uncertainty",
    });
    errors.set_data([
      {
        id: "first",
        x: new Date(1_700_000_000_000),
        y: 20,
        x_low: new Date(1_699_999_970_000),
        x_high: 1_700_000_030_000,
        y_low: 15,
        y_high: 26,
      },
      {
        id: "second",
        x: 1_700_000_060_000,
        y: 30,
        x_high: new Date(1_700_000_090_000),
        y_low: 25,
      },
    ]);

    let invalid_order = null;
    try {
      errors.update_data([{
        id: "first", x: 1_700_000_000_000, y: 20, x_low: 1_700_000_000_001,
      }]);
    } catch (error) {
      invalid_order = error.code;
    }
    const after_invalid_order = errors.data_at(0);

    let invalid_fractional = null;
    try {
      errors.update_data_typed({
        ids: ["first"],
        x_epoch_ms: new Float64Array([1_700_000_000_000]),
        y: new Float64Array([20]),
        x_low_epoch_ms: new Float64Array([1_699_999_999_999.5]),
        x_high_epoch_ms: new Float64Array([1_700_000_030_000]),
        y_low: new Float64Array([15]),
        y_high: new Float64Array([26]),
      });
    } catch (error) {
      invalid_fractional = error.code;
    }

    errors.update_data_typed({
      ids: ["second", "new"],
      x_epoch_ms: new Float64Array([1_700_000_070_000, 1_700_000_120_000]),
      y: new Float64Array([31, 45]),
      x_low_epoch_ms: new Float64Array([0, 1_700_000_100_000]),
      x_low_valid: new Uint8Array([0, 1]),
      x_high_epoch_ms: new Float64Array([1_700_000_095_000, 1_700_000_140_000]),
      y_low: new Float64Array([25, 40]),
      y_high: new Float64Array([0, 49]),
      y_high_valid: new Uint8Array([0, 1]),
    }, { max_rows: 3 });

    chart.resize(720, 520, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const before_restore = errors.accessibility_snapshot(0, 10);
    let hit = null;
    const geometry = pane.get_geometry();
    for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2 && hit === null; y += 2) {
      for (let x = 0; x < geometry.width; x += 2) {
        const candidate = chart.general_hit_test(pane.pane_index(), x, y);
        if (candidate?.series === errors.id) { hit = candidate; break; }
      }
    }

    const state = chart.export_state();
    errors.update_data([{
      id: "tail",
      x: new Date(1_700_000_180_000),
      y: 55,
      x_low: new Date(1_700_000_160_000),
      y_high: 60,
    }], { max_rows: 3 });
    const retained = errors.accessibility_snapshot(0, 10);

    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:720px;height:520px";
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(720, 520, 1);
    const restore = restored.import_state(state);
    const restored_errors = restored.panes().flatMap((candidate) => candidate.get_series())
      .find((series) => series.kind === "error_bar");
    const output = {
      invalid_order,
      invalid_fractional,
      after_invalid_order,
      before_restore,
      retained,
      restored_snapshot: restored_errors?.accessibility_snapshot(0, 10) ?? null,
      restore_version: restore.schema_version,
      hit,
      screenshot: chart.take_screenshot().toDataURL().length,
    };
    restored.remove(); restored_host.remove(); chart.remove(); host.remove();
    return output;
  });

  expect(result.invalid_order).toBe("invalid_data");
  expect(result.invalid_fractional).toBe("invalid_data");
  expect(result.after_invalid_order).toMatchObject({
    row_id: "first",
    x_label: "1700000000000",
    x_low: 1_699_999_970_000,
    x_high: 1_700_000_030_000,
    low: 15,
    high: 26,
  });
  expect(result.before_restore.items).toMatchObject([
    { row_id: "first", x_label: "1700000000000", x_low: 1_699_999_970_000, x_high: 1_700_000_030_000 },
    { row_id: "second", x_label: "1700000070000", x_low: null, x_high: 1_700_000_095_000, low: 25, high: null },
    { row_id: "new", x_label: "1700000120000", x_low: 1_700_000_100_000, x_high: 1_700_000_140_000, low: 40, high: 49 },
  ]);
  expect(result.retained.items.map((item) => item.row_id)).toEqual(["second", "new", "tail"]);
  expect(result.hit).toMatchObject({ series: expect.any(Number), row_id: expect.anything() });
  expect(result.restore_version).toBe(2);
  expect(result.restored_snapshot).toEqual(result.before_restore);
  expect(result.screenshot).toBeGreaterThan(1000);
});

test("range_area spans numeric, temporal, and category domains through the browser API", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:720px;height:760px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(720, 760, 1);

    const numeric_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    chart.add_axis({ id: "range-x", pane: numeric_pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "range-y", pane: numeric_pane.pane_index(), dimension: "y", scale: "linear" });
    const numeric = chart.add_series("range_area", {
      pane: numeric_pane.pane_index(), x_axis_id: "range-x", y_axis_id: "range-y", title: "Forecast",
    });
    numeric.set_data([
      { id: "a", x: 1, low: 2, high: 5, label: "A" },
      { id: "b", x: 2, low: 3, high: 7, label: "B" },
      { id: "gap", x: 3, low: null, high: 8 },
    ]);

    let invalid_range = null;
    try {
      numeric.update_data([{ id: "b", x: 2, low: 9, high: 4 }]);
    } catch (error) {
      invalid_range = error.code;
    }
    const after_invalid = numeric.data_at(1);
    numeric.update_data_typed({
      ids: ["b", "c"],
      labels: ["B2", "C"],
      x: new Float64Array([2.5, 4]),
      low: new Float64Array([4, 5]),
      high: new Float64Array([8, 9]),
    }, { max_rows: 4 });

    const temporal_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "temporal" },
    });
    chart.add_axis({ id: "range-time", pane: temporal_pane.pane_index(), dimension: "x", scale: "temporal" });
    chart.add_axis({ id: "range-time-y", pane: temporal_pane.pane_index(), dimension: "y", scale: "linear" });
    const temporal = chart.add_series("range_area", {
      pane: temporal_pane.pane_index(), x_axis_id: "range-time", y_axis_id: "range-time-y",
    });
    temporal.set_data_typed({
      ids: ["t1", "t2"],
      x_epoch_ms: new Float64Array([Date.UTC(2026, 0, 1), Date.UTC(2026, 0, 2)]),
      low: new Float64Array([10, 12]),
      high: new Float64Array([14, 16]),
    });

    const category_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "category", scale: "point" },
    });
    chart.add_axis({ id: "range-category", pane: category_pane.pane_index(), dimension: "x", scale: "point" });
    chart.add_axis({ id: "range-category-y", pane: category_pane.pane_index(), dimension: "y", scale: "linear" });
    const category = chart.add_series("range_area", {
      pane: category_pane.pane_index(), x_axis_id: "range-category", y_axis_id: "range-category-y",
    });
    category.set_data_typed({
      ids: ["q1", "q2"],
      categories: ["Q1", "Q2"],
      category_indices: new Uint32Array([0, 1]),
      low: new Float64Array([20, 22]),
      high: new Float64Array([28, 30]),
    });

    chart.resize(720, 760, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    let hit = null;
    const geometry = numeric_pane.get_geometry();
    for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2 && hit === null; y += 2) {
      for (let x = 0; x < geometry.width; x += 2) {
        const candidate = chart.general_hit_test(numeric_pane.pane_index(), x, y);
        if (candidate?.series === numeric.id) {
          hit = candidate;
          break;
        }
      }
    }

    const before_restore = [numeric, temporal, category].map((series) => series.accessibility_snapshot(0, 10));
    const state = chart.export_state();
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:720px;height:760px";
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(720, 760, 1);
    const restore_result = restored.import_state(state);
    const restored_ranges = restored.panes()
      .flatMap((pane) => pane.get_series())
      .filter((series) => series.kind === "range_area")
      .map((series) => series.accessibility_snapshot(0, 10));

    const snapshot = {
      invalid_range,
      after_invalid,
      hit,
      before_restore,
      restored_ranges,
      restore_version: restore_result.schema_version,
      screenshot: chart.take_screenshot().toDataURL().length,
    };
    restored.remove();
    restored_host.remove();
    chart.remove();
    host.remove();
    return snapshot;
  });

  expect(result.invalid_range).toBe("invalid_data");
  expect(result.after_invalid).toMatchObject({ row_id: "b", low: 3, high: 7, value: 7 });
  expect(result.hit).toMatchObject({ series: expect.any(Number), row_id: expect.anything() });
  expect(result.before_restore[0].items).toMatchObject([
    { row_id: "a", x_label: "1", label: "A", low: 2, high: 5 },
    { row_id: "b", x_label: "2.5", label: "B2", low: 4, high: 8 },
    { row_id: "gap", low: null, high: 8 },
    { row_id: "c", x_label: "4", label: "C", low: 5, high: 9 },
  ]);
  expect(result.before_restore[1].items).toMatchObject([
    { row_id: "t1", low: 10, high: 14 },
    { row_id: "t2", low: 12, high: 16 },
  ]);
  expect(result.before_restore[2].items).toMatchObject([
    { row_id: "q1", x_label: "Q1", low: 20, high: 28 },
    { row_id: "q2", x_label: "Q2", low: 22, high: 30 },
  ]);
  expect(result.restore_version).toBe(2);
  expect(result.restored_ranges).toEqual(result.before_restore);
  expect(result.screenshot).toBeGreaterThan(1000);
});

for (const backend of ["canvas2d", "webgpu"]) {
  test(`manual resize matches fresh general bar layout and click (${backend})`, async ({ page, browserName }, testInfo) => {
    test.skip(backend === "webgpu" && browserName !== "chromium", "SwiftShader WebGPU uses the Chromium project flags");
    await page.goto(`/?backend=${backend}${backend === "canvas2d" ? "&forceFallbackAdapter=1" : ""}`);
    const result = await page.evaluate(async (backend) => {
      const { create_chart } = await import("/dist/aeris_charts_financial.js");
      const create = async (left, width, height) => {
        const host = document.createElement("div");
        host.style.cssText = `position:fixed;left:${left}px;top:0;width:${width}px;height:${height}px;z-index:10000`;
        document.body.appendChild(host);
        const chart = await create_chart(host, {
          backend, autoSize: false,
          initialPane: { horizontal_domain: { type: "category", scale: "band" } },
        });
        chart.resize(width, height, 1);
        chart.add_axis({ id: "x", pane: 0, dimension: "x", scale: "band" });
        chart.add_axis({ id: "y", pane: 0, dimension: "y", scale: "linear", domain: [0, 10] });
        const series = chart.add_series("column", {
          pane: 0, x_axis_id: "x", y_axis_id: "y", color: "#ff0000",
          bar_gap: 18, bar_max_width: 32,
        });
        series.set_data([
          { id: "a", x: "A", y: 8 },
          { id: "b", x: "B", y: 6 },
          { id: "c", x: "C", y: 4 },
        ]);
        return { host, chart, series };
      };
      const resized = await create(0, 640, 360);
      resized.host.style.width = "400px";
      resized.host.style.height = "240px";
      resized.chart.resize(400, 240, 1);
      const fresh = await create(500, 400, 240);
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      const screenshot_pixels = (chart) => {
        const screenshot = chart.take_screenshot();
        const data = screenshot.getContext("2d").getImageData(0, 0, 400, 240).data;
        const red = [];
        for (let y = 0; y < 240; y++) {
          for (let x = 0; x < 400; x++) {
            const i = (y * 400 + x) * 4;
            if (data[i] > data[i + 1] + 80 && data[i] > data[i + 2] + 80) red.push([x, y]);
          }
        }
        return { red, data };
      };
      const old = screenshot_pixels(resized.chart);
      const current = screenshot_pixels(fresh.chart);
      const geometry = resized.chart.panes()[0].get_geometry();
      // The median pixel can sit on a partially covered edge after a font or layout change.
      // Probe the center of the painted bar at that row in both hit-test paths.
      const [mx, my] = old.red[Math.floor(old.red.length / 2)];
      const row = old.red.filter(([, y]) => y === my).map(([x]) => x);
      let left = mx;
      let right = mx;
      while (row.includes(left - 1)) left--;
      while (row.includes(right + 1)) right++;
      const picked = [Math.floor((left + right) / 2), my];
      const direct_hit = picked && resized.chart.general_hit_test(0, picked[0] - geometry.left, picked[1]);
      let axis_pixels_match = true;
      for (let y = 0; y < 240 && axis_pixels_match; y++) {
        for (let x = 0; x < 400; x++) {
          if (x >= geometry.left && y < 215) continue; // Left Y strip and bottom X strip.
          const i = (y * 400 + x) * 4;
          if (old.data[i] !== current.data[i] || old.data[i + 1] !== current.data[i + 1] ||
              old.data[i + 2] !== current.data[i + 2] || old.data[i + 3] !== current.data[i + 3]) {
            axis_pixels_match = false;
            break;
          }
        }
      }
      window.__resize_regression = { resized, fresh };
      return {
        backend: resized.chart.backend(),
        old_pixel_count: old.red.length,
        fresh_pixel_count: current.red.length,
        pixels_match: old.red.length === current.red.length &&
          old.red.every(([x, y], i) => x === current.red[i][0] && y === current.red[i][1]),
        axis_pixels_match,
        picked, direct_hit,
        geometry,
      };
    }, backend);
    expect(result.backend).toBe(backend);
    expect(result.old_pixel_count).toBeGreaterThan(100);
    expect(result.direct_hit).toMatchObject({ series: expect.any(Number), row_id: expect.any(String) });
    const image = await page.screenshot({ clip: { x: 0, y: 0, width: 900, height: 240 } });
    await testInfo.attach(`resized-bars-${backend}.png`, { body: image, contentType: "image/png" });
    const png = PNG.sync.read(image);
    const scale = png.width / 900;
    let resized_dom_bars = 0;
    let fresh_dom_bars = 0;
    let differing_dom_bars = 0;
    for (let y = 0; y < 240; y++) {
      for (let x = 0; x < 400; x++) {
        const red = (cssX) => {
          const offset = (Math.floor((y + 0.5) * scale) * png.width +
            Math.floor((cssX + 0.5) * scale)) * 4;
          return png.data[offset] > png.data[offset + 1] + 80 &&
            png.data[offset] > png.data[offset + 2] + 80;
        };
        const resized_red = red(x);
        const fresh_red = red(500 + x);
        if (resized_red) resized_dom_bars++;
        if (fresh_red) fresh_dom_bars++;
        if (resized_red !== fresh_red) differing_dom_bars++;
      }
    }
    expect(resized_dom_bars, `${backend} presented red bars`).toBeGreaterThan(100);
    expect(fresh_dom_bars).toBe(resized_dom_bars);
    expect(differing_dom_bars, `${backend} presented resized/fresh pixel masks`).toBe(0);
    await page.mouse.click(result.picked[0], result.picked[1]);
    const selected = await page.evaluate(() => {
      const { resized, fresh } = window.__resize_regression;
      const hit = resized.chart.general_selected_hit();
      resized.chart.remove();
      resized.host.remove();
      fresh.chart.remove();
      fresh.host.remove();
      delete window.__resize_regression;
      return hit;
    });
    expect(selected).toMatchObject({ row_id: result.direct_hit.row_id });
    expect(result.pixels_match, `resized/fresh red bar pixels (${result.old_pixel_count}/${result.fresh_pixel_count})`).toBe(true);
    expect(result.axis_pixels_match, "resized/fresh axis pixels").toBe(true);
  });
}

for (const backend of ["canvas2d", "webgpu"]) {
test(`XY lines and areas clip the explicit Y view in pixels and exact hits (${backend})`, async ({ page, browserName }, testInfo) => {
  test.skip(backend === "webgpu" && browserName !== "chromium", "SwiftShader WebGPU uses the Chromium project flags");
  await page.goto(`/?backend=${backend}${backend === "canvas2d" ? "&forceFallbackAdapter=1" : ""}`);
  const result = await page.evaluate(async (backend) => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const cases = [];
    window.__clip_regression = [];
    for (const [index, kind] of ["xy_line", "xy_area"].entries()) {
      const host = document.createElement("div");
      host.style.cssText = `position:fixed;left:${index * 540}px;top:0;width:520px;height:320px;background:#fff;z-index:10000`;
      document.body.appendChild(host);
      const chart = await create_chart(host, {
        backend, autoSize: false,
        initialPane: { horizontal_domain: { type: "continuous", scale: "linear" } },
      });
      window.__clip_regression.push({ chart, host });
      chart.resize(520, 320, 1);
      const pane = chart.panes()[0];
      chart.add_axis({ id: "x", pane: 0, dimension: "x", scale: "linear", domain: [0, 10], title: "Bottom axis" });
      const y_axis = chart.add_axis({ id: "y", pane: 0, dimension: "y", scale: "linear", domain: [0, 20] });
      const series = chart.add_series(kind, {
        pane: 0, x_axis_id: "x", y_axis_id: "y", color: "#ff0000", line_width: 3,
        ...(kind === "xy_area" ? { baseline_value: 5, fill_opacity: 1 } : {}),
      });
      series.set_data([
        { id: "left", x: -10, y: -10 },
        { id: "middle", x: 5, y: 10 },
        { id: "right", x: 20, y: 30 },
      ]);
      y_axis.zoom(2, 10); // Explicit Y view [5, 15]; both ends cross plot edges and axis strips.
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      const g = pane.get_geometry();
      const screenshot = chart.take_screenshot();
      const pixels = screenshot.getContext("2d").getImageData(0, 0, 520, 320).data;
      const red = (x, y) => {
        const offset = (Math.floor(y) * 520 + Math.floor(x)) * 4;
        return pixels[offset] > pixels[offset + 1] + 35 && pixels[offset] > pixels[offset + 2] + 35;
      };
      const middle_x = Math.floor(g.width / 2);
      const scan = (x) => {
        const result = [];
        for (let y = g.top + 20; y < g.top + g.height - 50; y++) {
          if (red(x, y)) result.push(y);
        }
        return result;
      };
      const inside_pixels = scan(Math.floor(g.left + middle_x));
      const outside_pixels = scan(Math.floor(g.left - 8));
      const inside_y = inside_pixels[Math.floor(inside_pixels.length / 2)];
      let axis_strip_ink = 0;
      for (let y = Math.floor(g.top + g.height - 20); y < g.top + g.height; y++) {
        for (let x = Math.floor(g.left + 8); x < g.left + g.width - 8; x++) {
          if (red(x, y)) axis_strip_ink++;
        }
      }
      cases.push({
        kind,
        backend: chart.backend(),
        pane: g,
        axis_strip_ink,
        inside_pixels: inside_pixels.length,
        outside_pixels: outside_pixels.length,
        inside_hit: chart.general_hit_test(0, middle_x, inside_y),
        outside_left_hit: chart.general_hit_test(0, -8, inside_y),
        outside_right_hit: chart.general_hit_test(0, g.width + 8, inside_y),
        outside_bottom_hit: chart.general_hit_test(0, middle_x, g.top + g.height - 8),
      });
    }
    return cases;
  }, backend);
  const image = await page.screenshot({ clip: { x: 0, y: 0, width: 1060, height: 320 } });
  await testInfo.attach(`plot-clip-${backend}.png`, { body: image, contentType: "image/png" });
  const png = PNG.sync.read(image);
  const screenshot_scale = png.width / 1060;
  for (const entry of result) {
    expect(entry.backend).toBe(backend);
    expect(entry.inside_pixels, entry.kind).toBeGreaterThan(0);
    expect(entry.outside_pixels, entry.kind).toBe(0);
    expect(entry.axis_strip_ink, entry.kind).toBe(0);
    expect(entry.inside_hit, entry.kind).toMatchObject({ row_id: expect.any(String) });
    expect(entry.outside_left_hit, entry.kind).toBeNull();
    expect(entry.outside_right_hit, entry.kind).toBeNull();
    expect(entry.outside_bottom_hit, entry.kind).toBeNull();
  }
  // The actual presented backend, not only the Canvas2D screenshot path, must keep
  // the reserved X-axis strip clear of series-colored ink while retaining its labels.
  for (const [index, entry] of result.entries()) {
    let ink = 0;
    let labels = 0;
    for (let y = Math.floor(entry.pane.top + entry.pane.height - 20); y < entry.pane.top + entry.pane.height; y++) {
      for (let x = Math.floor(entry.pane.left + index * 540 + 8); x < entry.pane.left + index * 540 + entry.pane.width - 8; x++) {
        const offset = (Math.floor((y + 0.5) * screenshot_scale) * png.width +
          Math.floor((x + 0.5) * screenshot_scale)) * 4;
        if (png.data[offset] > png.data[offset + 1] + 35 && png.data[offset] > png.data[offset + 2] + 35) ink++;
        if (png.data[offset] < 130 && png.data[offset + 1] < 130 &&
            png.data[offset + 2] < 130 && png.data[offset + 3] > 200) labels++;
      }
    }
    expect(ink, `${entry.kind} presented ${backend} axis strip`).toBe(0);
    expect(labels, `${entry.kind} keeps axis labels outside plot clip`).toBeGreaterThan(12);
  }
  await page.evaluate(() => { for (const { chart, host } of window.__clip_regression) { chart.remove(); host.remove(); } });
});
}

test("range_bar renders category low/high rectangles with exact browser hits", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:640px;height:420px;z-index:10000";
    document.body.appendChild(host);
    const chart = await create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(640, 420, 1);
    const pane = chart.add_pane({ preserve_empty: true, horizontal_domain: { type: "category", scale: "band" } });
    chart.add_axis({ id: "range-bar-x", pane: pane.pane_index(), dimension: "x", scale: "band" });
    chart.add_axis({ id: "range-bar-y", pane: pane.pane_index(), dimension: "y", scale: "linear" });
    const series = chart.add_series("range_bar", {
      pane: pane.pane_index(), x_axis_id: "range-bar-x", y_axis_id: "range-bar-y",
    });
    series.set_data([
      { id: "a", x: "A", low: 1, high: 3 },
      { id: "b", x: "B", low: 2, high: 5 },
    ]);
    chart.resize(640, 420, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const geometry = pane.get_geometry();
    const exact_rows = new Set();
    for (let y = geometry.top + 2; y < geometry.top + geometry.height - 2 && exact_rows.size < 2; y += 2) {
      for (let x = 2; x < geometry.width - 2; x += 2) {
        const hit = chart.general_hit_test(pane.pane_index(), x, y);
        if (hit?.series === series.id) exact_rows.add(hit.row_id);
      }
    }
    const snapshot = series.data_at(0);
    const state = chart.export_state();
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:640px;height:420px";
    document.body.appendChild(restored_host);
    const restored = await create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(640, 420, 1);
    const restore_result = restored.import_state(state);
    const restored_series = restored.panes()[1]?.get_series().find((candidate) => candidate.kind === "range_bar")
      ?? restored.panes()[0]?.get_series().find((candidate) => candidate.kind === "range_bar");
    const restored_snapshot = restored_series?.data_at(0);
    restored.remove();
    restored_host.remove();
    chart.remove();
    host.remove();
    return { kind: series.kind, snapshot, exact_rows: [...exact_rows].sort(), restore_version: restore_result.schema_version, restored_kind: restored_series?.kind, restored_snapshot };
  });
  expect(result.kind).toBe("range_bar");
  expect(result.snapshot).toMatchObject({ low: 1, high: 3 });
  expect(result.exact_rows).toEqual(["a", "b"]);
  expect(result.restore_version).toBe(2);
  expect(result.restored_kind).toBe("range_bar");
  expect(result.restored_snapshot).toMatchObject({ low: 1, high: 3 });
});

test("xy_line and xy_area span general domains and restore through V2", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  const result = await page.evaluate(async () => {
    const api = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, {
      position: "fixed",
      width: "720px",
      height: "640px",
      left: "0",
      top: "0",
      zIndex: "10000",
    });
    document.body.appendChild(host);
    const chart = await api.create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(720, 640, 1);

    const numeric_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    chart.add_axis({ id: "line-x", pane: numeric_pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "line-y", pane: numeric_pane.pane_index(), dimension: "y", scale: "linear" });
    const numeric_line = chart.add_series("xy_line", {
      pane: numeric_pane.pane_index(),
      x_axis_id: "line-x",
      y_axis_id: "line-y",
      title: "Numeric trend",
      color: "#336699",
      data_labels: true,
    });
    numeric_line.set_data([
      { id: "n0", x: 0, y: 0 },
      { id: "n1", x: 1, y: 1 },
      { id: "gap", x: 2, y: null },
      { id: "n3", x: 3, y: 3 },
      { id: "n4", x: 4, y: 4 },
    ]);

    const temporal_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "temporal" },
    });
    const temporal_axis = chart.add_axis({ id: "time-x", pane: temporal_pane.pane_index(), dimension: "x", scale: "temporal" });
    chart.add_axis({ id: "time-y", pane: temporal_pane.pane_index(), dimension: "y", scale: "linear" });
    const temporal_line = chart.add_series("xy_line", {
      pane: temporal_pane.pane_index(),
      x_axis_id: "time-x",
      y_axis_id: "time-y",
      title: "Temporal trend",
    });
    temporal_line.set_data_typed({
      ids: [1, 2, 3],
      x_epoch_ms: new Float64Array([1_700_000_000_000, 1_700_000_060_000, 1_700_000_120_000]),
      y: new Float64Array([10, 12, 11]),
    });
    temporal_line.update_data([
      { id: 2, x: new Date(1_700_000_060_000), y: 13 },
    ]);
    let temporal_rejection = null;
    try {
      temporal_line.set_data_typed({
        ids: [9],
        x_epoch_ms: new Float64Array([1_700_000_000_000.5]),
        y: new Float64Array([99]),
      });
    } catch (error) {
      temporal_rejection = error.code;
    }
    const temporal_after_rejection = temporal_line.accessibility_snapshot(0, 10);
    temporal_axis.zoom(2, 1_700_000_060_000);
    temporal_axis.pan(0.25);
    let temporal_view_rejection = null;
    try {
      temporal_axis.zoom(2, 1_700_000_060_000.5);
    } catch (error) {
      temporal_view_rejection = error.code;
    }
    temporal_axis.reset_view();

    const category_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "category", scale: "point" },
    });
    chart.add_axis({ id: "point-x", pane: category_pane.pane_index(), dimension: "x", scale: "point" });
    chart.add_axis({ id: "point-y", pane: category_pane.pane_index(), dimension: "y", scale: "linear" });
    const category_line = chart.add_series("xy_line", {
      pane: category_pane.pane_index(),
      x_axis_id: "point-x",
      y_axis_id: "point-y",
      title: "Category trend",
    });
    category_line.set_data([
      { id: "a", x: "A", y: 3 },
      { id: "b", x: "B", y: 1 },
      { id: "c", x: "C", y: 2 },
    ]);
    const category_area = chart.add_series("xy_area", {
      pane: category_pane.pane_index(),
      x_axis_id: "point-x",
      y_axis_id: "point-y",
      title: "Category area",
      color: "#7e57c2",
    });
    category_area.set_data([
      { id: "aa", x: "A", y: 1 },
      { id: "ab", x: "B", y: 2 },
      { id: "ac", x: "C", y: 1.5 },
    ]);

    chart.resize(720, 640, 1);
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const geometry = numeric_pane.get_geometry();
    let hit = null;
    for (let y = geometry.top + 4; y < geometry.top + geometry.height - 4 && hit === null; y += 2) {
      for (let x = 0; x < geometry.width; x += 2) {
        const candidate = chart.general_hit_test(numeric_pane.pane_index(), x, y);
        if (candidate?.series === numeric_line.id) {
          hit = candidate;
          break;
        }
      }
    }

    const state = chart.export_state();
    const restored_host = document.createElement("div");
    restored_host.style.cssText = "position:fixed;left:-10000px;top:0;width:720px;height:640px";
    document.body.appendChild(restored_host);
    const restored = await api.create_chart(restored_host, { backend: "canvas2d", autoSize: false });
    restored.resize(720, 640, 1);
    const restore_result = restored.import_state(state);
    const restored_kinds = restored.panes()
      .flatMap((pane) => pane.get_series())
      .map((series) => series.kind ?? series.series_type());

    const snapshot = {
      state_version: state.schema_version,
      restore_version: restore_result.schema_version,
      restored_kinds,
      numeric_gap: numeric_line.data_at(2),
      numeric_accessibility: numeric_line.accessibility_snapshot(0, 10),
      temporal_accessibility: temporal_after_rejection,
      category_accessibility: category_line.accessibility_snapshot(0, 10),
      area_accessibility: category_area.accessibility_snapshot(0, 10),
      temporal_rejection,
      temporal_view_rejection,
      hit,
      screenshot: chart.take_screenshot().toDataURL().length,
    };
    restored.remove();
    restored_host.remove();
    chart.remove();
    host.remove();
    return snapshot;
  });

  expect(result.state_version).toBe(2);
  expect(result.restore_version).toBe(2);
  expect(result.restored_kinds.filter((kind) => kind === "xy_line")).toHaveLength(3);
  expect(result.restored_kinds.filter((kind) => kind === "xy_area")).toHaveLength(1);
  expect(result.numeric_gap).toMatchObject({ row_id: "gap", x_label: "2", value: null });
  expect(result.numeric_accessibility.items.map((item) => item.value)).toEqual([0, 1, null, 3, 4]);
  expect(result.temporal_rejection).toBe("invalid_data");
  expect(result.temporal_view_rejection).toBe("invalid_options");
  expect(result.temporal_accessibility.items).toMatchObject([
    { row_id: 1, x_label: "1700000000000", value: 10 },
    { row_id: 2, x_label: "1700000060000", value: 13 },
    { row_id: 3, x_label: "1700000120000", value: 11 },
  ]);
  expect(result.category_accessibility.items.map((item) => item.x_label)).toEqual(["A", "B", "C"]);
  expect(result.area_accessibility.items.map((item) => item.value)).toEqual([1, 2, 1.5]);
  expect(result.hit).toMatchObject({ series: expect.any(Number), row_id: expect.anything() });
  expect(result.screenshot).toBeGreaterThan(1000);
});

test("general columns, points, lines, and ranges participate in the shared keyboard accessibility controller", async ({ page }) => {
  await page.goto("/?backend=canvas2d&forceFallbackAdapter=1");
  await page.waitForFunction(() => window.__chart?.backend?.() === "canvas2d");

  await page.evaluate(async () => {
    const api = await import("/dist/aeris_charts_financial.js");
    const host = document.createElement("div");
    Object.assign(host.style, {
      position: "fixed",
      width: "640px",
      height: "480px",
      left: "0",
      top: "0",
      zIndex: "10000",
    });
    host.id = "general-keyboard-host";
    document.body.appendChild(host);
    const chart = await api.create_chart(host, { backend: "canvas2d", autoSize: false });
    chart.resize(640, 480, 1);

    const category_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "category", scale: "band" },
    });
    chart.add_axis({ id: "kbd-month", pane: category_pane.pane_index(), dimension: "x", scale: "band" });
    chart.add_axis({ id: "kbd-revenue", pane: category_pane.pane_index(), dimension: "y", scale: "linear" });
    const columns = chart.add_series("column", {
      pane: category_pane.pane_index(),
      x_axis_id: "kbd-month",
      y_axis_id: "kbd-revenue",
      title: "Keyboard revenue",
    });
    columns.set_data([
      { id: "jan", x: "Jan", y: 10 },
      { id: "feb", x: "Feb", y: 20 },
      { id: "mar", x: "Mar", y: 30 },
    ]);

    const scatter_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    chart.add_axis({ id: "kbd-x", pane: scatter_pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "kbd-y", pane: scatter_pane.pane_index(), dimension: "y", scale: "linear" });
    const scatter = chart.add_series("scatter", {
      pane: scatter_pane.pane_index(),
      x_axis_id: "kbd-x",
      y_axis_id: "kbd-y",
      title: "Keyboard samples",
    });
    scatter.set_data([
      { id: 1, x: -10, y: -5 },
      { id: 2, x: 0, y: 0, label: "Center" },
      { id: 3, x: 10, y: 5 },
    ]);

    const line_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    chart.add_axis({ id: "kbd-line-x", pane: line_pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "kbd-line-y", pane: line_pane.pane_index(), dimension: "y", scale: "linear" });
    const line = chart.add_series("xy_line", {
      pane: line_pane.pane_index(),
      x_axis_id: "kbd-line-x",
      y_axis_id: "kbd-line-y",
      title: "Keyboard trend",
    });
    line.set_data([
      { id: "l1", x: -2, y: 1 },
      { id: "l2", x: 0, y: 3 },
      { id: "l3", x: 2, y: 2 },
    ]);

    const range_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    chart.add_axis({ id: "kbd-range-x", pane: range_pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "kbd-range-y", pane: range_pane.pane_index(), dimension: "y", scale: "linear" });
    const range = chart.add_series("range_area", {
      pane: range_pane.pane_index(),
      x_axis_id: "kbd-range-x",
      y_axis_id: "kbd-range-y",
      title: "Keyboard forecast",
    });
    range.set_data([
      { id: "r1", x: -2, low: 1, high: 3 },
      { id: "r2", x: 0, low: 2, high: 5, label: "Expected" },
      { id: "r3", x: 2, low: 3, high: 6 },
    ]);

    const horizontal_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "continuous", scale: "linear" },
    });
    chart.add_axis({ id: "kbd-hbar-x", pane: horizontal_pane.pane_index(), dimension: "x", scale: "linear" });
    chart.add_axis({ id: "kbd-hbar-y", pane: horizontal_pane.pane_index(), dimension: "y", scale: "band" });
    const horizontal = chart.add_series("horizontal_bar", {
      pane: horizontal_pane.pane_index(),
      x_axis_id: "kbd-hbar-x",
      y_axis_id: "kbd-hbar-y",
      title: "Keyboard horizontal bars",
    });
    horizontal.set_data([
      { id: "h1", x: "North", y: 12 },
      { id: "h2", x: "South", y: -4, label: "South delta" },
      { id: "h3", x: "West", y: 8 },
    ]);

    const box_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "category", scale: "band" },
    });
    chart.add_axis({ id: "kbd-box-x", pane: box_pane.pane_index(), dimension: "x", scale: "band" });
    chart.add_axis({ id: "kbd-box-y", pane: box_pane.pane_index(), dimension: "y", scale: "linear" });
    const boxes = chart.add_series("box_plot", {
      pane: box_pane.pane_index(),
      x_axis_id: "kbd-box-x",
      y_axis_id: "kbd-box-y",
      title: "Keyboard distributions",
    });
    boxes.set_data([
      { id: "b1", x: "North", min: 5, q1: 10, median: 15, q3: 20, max: 28 },
      { id: "b2", x: "South", min: 12, q1: 18, median: 24, q3: 30, max: 40, label: "South spread" },
      { id: "b3", x: "West", min: 7, q1: 11, median: 16, q3: 22, max: 29 },
    ]);

    const heat_pane = chart.add_pane({
      preserve_empty: true,
      horizontal_domain: { type: "category", scale: "band" },
    });
    chart.add_axis({ id: "kbd-heat-x", pane: heat_pane.pane_index(), dimension: "x", scale: "band" });
    chart.add_axis({ id: "kbd-heat-y", pane: heat_pane.pane_index(), dimension: "y", scale: "band" });
    const heatmap = chart.add_series("heatmap_grid", {
      pane: heat_pane.pane_index(),
      x_axis_id: "kbd-heat-x",
      y_axis_id: "kbd-heat-y",
      title: "Keyboard heatmap",
    });
    heatmap.set_data([
      { id: "c1", x: "Jan", y: "North", value: 10 },
      { id: "c2", x: "Jan", y: "South", value: 20, label: "South January" },
      { id: "c3", x: "Feb", y: "North", value: 30 },
    ]);

    const accessibility = api.enable_accessibility(chart, {
      chart_title: (pane) => pane === category_pane.pane_index()
        ? "Category keyboard pane"
        : pane === scatter_pane.pane_index()
          ? "Scatter keyboard pane"
          : pane === line_pane.pane_index()
            ? "Line keyboard pane"
            : pane === range_pane.pane_index()
              ? "Range keyboard pane"
              : pane === horizontal_pane.pane_index()
                ? "Horizontal bar keyboard pane"
                : pane === box_pane.pane_index()
                  ? "Box plot keyboard pane"
                  : pane === heat_pane.pane_index()
                    ? "Heatmap keyboard pane"
              : "Financial pane",
      data_scope: "all",
      show_shortcuts: true,
    });
    window.__general_keyboard = { chart, host, columns, scatter, line, range, horizontal, boxes, heatmap, accessibility };
  });

  const layers = page.locator("#general-keyboard-host .aeris_charts-a11y-layer");
  await expect(layers).toHaveCount(8);

  await layers.nth(1).focus();
  await page.keyboard.press("Home");
  const category_region = layers.nth(1).locator(".aeris_charts-a11y-live-region");
  await expect(category_region).toContainText("Jan");

  await page.evaluate(() => {
    window.__general_keyboard.columns.set_data([
      { id: "feb", x: "Feb", y: 20 },
      { id: "jan", x: "Jan", y: 11 },
      { id: "mar", x: "Mar", y: 30 },
    ]);
  });
  await page.keyboard.press("ArrowRight");
  await expect(category_region).toContainText("Mar");
  const category_text = await category_region.textContent();
  expect(category_text).toContain("Mar");
  expect(category_text).toContain("Point 3 of 3");

  await layers.nth(2).focus();
  await page.keyboard.press("End");
  const scatter_region = layers.nth(2).locator(".aeris_charts-a11y-live-region");
  await expect(scatter_region).toContainText("Keyboard samples");
  const scatter_text = await scatter_region.textContent();
  expect(scatter_text).toContain("Keyboard samples");
  expect(scatter_text).toContain("10");
  expect(scatter_text).toContain("Point 3 of 3");

  await page.keyboard.press("Space");
  await expect(scatter_region).toContainText("Selected");
  expect(await page.evaluate(() => window.__general_keyboard.chart.general_selected_hit()?.row)).toBe(2);
  await page.keyboard.press("Escape");
  expect(await page.evaluate(() => window.__general_keyboard.chart.general_selected_hit())).toBeNull();

  const before_zoom = await page.evaluate(() => window.__general_keyboard.chart.take_screenshot().toDataURL());
  await page.keyboard.press("+");
  await page.waitForTimeout(30);
  const after_zoom = await page.evaluate(() => window.__general_keyboard.chart.take_screenshot().toDataURL());
  expect(after_zoom).not.toBe(before_zoom);

  await page.keyboard.press("Enter");
  await expect(scatter_region).toContainText("Selected Keyboard samples");
  expect(await page.evaluate(() => window.__general_keyboard.chart.general_selected_hit()?.row)).toBe(2);

  await layers.nth(3).focus();
  await page.keyboard.press("Home");
  await page.keyboard.press("ArrowRight");
  const line_region = layers.nth(3).locator(".aeris_charts-a11y-live-region");
  await expect(line_region).toContainText("Keyboard trend");
  const line_text = await line_region.textContent();
  expect(line_text).toContain("Keyboard trend");
  expect(line_text).toContain("Point 2 of 3");
  const line_before_zoom = await page.evaluate(() => window.__general_keyboard.chart.take_screenshot().toDataURL());
  await page.keyboard.press("+");
  await page.waitForTimeout(30);
  const line_after_zoom = await page.evaluate(() => window.__general_keyboard.chart.take_screenshot().toDataURL());
  expect(line_after_zoom).not.toBe(line_before_zoom);

  await layers.nth(4).focus();
  await page.keyboard.press("Home");
  await page.keyboard.press("ArrowRight");
  const range_region = layers.nth(4).locator(".aeris_charts-a11y-live-region");
  await expect(range_region).toContainText("Keyboard forecast");
  const range_text = await range_region.textContent();
  expect(range_text).toContain("Expected");
  expect(range_text).toContain("2 to 5");
  expect(range_text).toContain("Point 2 of 3");
  const range_before_zoom = await page.evaluate(() => window.__general_keyboard.chart.take_screenshot().toDataURL());
  await page.keyboard.press("+");
  await page.waitForTimeout(30);
  const range_after_zoom = await page.evaluate(() => window.__general_keyboard.chart.take_screenshot().toDataURL());
  expect(range_after_zoom).not.toBe(range_before_zoom);

  await layers.nth(5).focus();
  await page.keyboard.press("Home");
  await page.keyboard.press("ArrowRight");
  const horizontal_region = layers.nth(5).locator(".aeris_charts-a11y-live-region");
  await expect(horizontal_region).toContainText("Keyboard horizontal bars");
  const horizontal_text = await horizontal_region.textContent();
  expect(horizontal_text).toContain("South delta");
  expect(horizontal_text).toContain("Point 2 of 3");

  await layers.nth(6).focus();
  await page.keyboard.press("Home");
  await page.keyboard.press("ArrowRight");
  const box_region = layers.nth(6).locator(".aeris_charts-a11y-live-region");
  await expect(box_region).toContainText("Keyboard distributions");
  const box_text = await box_region.textContent();
  expect(box_text).toContain("South spread");
  expect(box_text).toContain("q1");
  expect(box_text).toContain("median");
  expect(box_text).toContain("q3");
  expect(box_text).toContain("Point 2 of 3");

  await layers.nth(7).focus();
  await page.keyboard.press("Home");
  await page.keyboard.press("ArrowRight");
  const heat_region = layers.nth(7).locator(".aeris_charts-a11y-live-region");
  await expect(heat_region).toContainText("Keyboard heatmap");
  const heat_text = await heat_region.textContent();
  expect(heat_text).toContain("South January");
  expect(heat_text).toContain("South");
  expect(heat_text).toContain("20");
  expect(heat_text).toContain("Point 2 of 3");

  await page.evaluate(() => {
    window.__general_keyboard.accessibility.detach();
    window.__general_keyboard.chart.remove();
    window.__general_keyboard.host.remove();
    delete window.__general_keyboard;
  });
});
