import { test, expect } from "@playwright/test";
import { PNG } from "pngjs";
import { crop_png, count_different, max_channel_delta } from "./parity_pixels.mjs";

test("custom SMA matches built-in values and dispatches tail updates", async ({ page }) => {
  await page.goto("/?backend=canvas2d");
  await page.waitForFunction(() => window.__chart?.backend?.() !== undefined);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    const calls = [];
    chart.register_custom_study({
      type: "test.sma", version: 1, title: "Custom SMA",
      parameters: [{ name: "period", parameter_type: "integer", default: 3, min: 1, max: 100 }],
      outputs: [{ name: "average", plot: "line", pane: "price" }],
      init: (params) => ({ period: params.period }),
      update: (state, ctx) => {
        calls.push(["update", ctx.from, ctx.length, ctx.tail,
          [ctx.time, ctx.open, ctx.high, ctx.low, ctx.close, ctx.volume]
            .every((column) => column instanceof Float64Array && column.length === ctx.length),
          ctx.outputs[0].length === ctx.length - ctx.from]);
        for (let i = ctx.from; i < ctx.length; i++) {
          let sum = 0;
          for (let j = i - state.period + 1; j <= i; j++) sum += ctx.close[j];
          ctx.outputs[0][i - ctx.from] = i >= state.period - 1 ? sum / state.period : NaN;
        }
      },
      rebuild: (state, ctx) => {
        calls.push(["rebuild", ctx.from, ctx.length, ctx.tail,
          [ctx.time, ctx.open, ctx.high, ctx.low, ctx.close, ctx.volume]
            .every((column) => column instanceof Float64Array && column.length === ctx.length),
          ctx.outputs[0].length === ctx.length - ctx.from]);
        for (let i = ctx.from; i < ctx.length; i++) {
          let sum = 0;
          for (let j = Math.max(0, i - state.period + 1); j <= i; j++) sum += ctx.close[j];
          ctx.outputs[0][i - ctx.from] = i >= state.period - 1 ? sum / state.period : NaN;
        }
      },
    });
    const source = chart.add_series("line");
    source.set_data(Array.from({ length: 8 }, (_, i) => ({ time: 1701000000 + 60 * i, value: i + 1 })));
    const custom = chart.add_custom_study("test.sma", source)[0];
    const builtin = chart.add_sma(source, 3);
    const snapshots = [custom.data(), builtin.data()];
    source.update({ time: 1701000480, value: 9 });
    source.update({ time: 1701000480, value: 12 });
    source.update({ time: 1701000180, value: 5 });
    return { calls, snapshots, after: [custom.data(), builtin.data()],
      info: { kind: custom.indicator_info().kind, params: custom.indicator_info().parameters.custom } };
  });
  expect(result.snapshots[0].filter(({ value }) => value !== undefined)).toEqual(result.snapshots[1]);
  expect(result.after[0].filter(({ value }) => value !== undefined)).toEqual(result.after[1]);
  expect(result.info).toEqual({ kind: "test.sma", params: { period: 3 } });
  expect(result.calls.some(([kind, , , tail]) => kind === "update" && tail)).toBe(true);
  expect(result.calls.some(([kind, , , tail]) => kind === "rebuild" && !tail)).toBe(true);
  expect(result.calls.every(([, , , , inputs, outputs]) => inputs && outputs)).toBe(true);
});

test("leading whitespace trims built-in and custom outputs and preserves chains after correction", async ({ page }) => {
  await page.goto("/?backend=canvas2d");
  await page.waitForFunction(() => window.__chart?.backend?.() !== undefined);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    const period = 3;
    const formula = (name, close, row) => {
      if (!Number.isFinite(close[row])) return NaN;
      if (name === "sma") {
        const window = close.slice(row + 1 - period, row + 1);
        return window.length === period && window.every(Number.isFinite)
          ? window.reduce((sum, value) => sum + value, 0) / period : NaN;
      }
      const valid = close.slice(0, row + 1).filter(Number.isFinite);
      if (name === "ema") {
        if (valid.length < period) return NaN;
        let value = valid.slice(0, period).reduce((sum, sample) => sum + sample, 0) / period;
        for (const sample of valid.slice(period)) value += (sample - value) * 0.5;
        return value;
      }
      return NaN;
    };
    for (const name of ["sma", "ema"]) {
      chart.register_custom_study({
        type: `test.trim.${name}`, version: 1, title: name, parameters: [],
        outputs: [{ name, plot: "line", pane: "price" }],
        init: () => null,
        rebuild: (_state, ctx) => {
          for (let row = ctx.from; row < ctx.length; row++) {
            ctx.outputs[0][row - ctx.from] = formula(name, ctx.close, row);
          }
        },
      });
    }
    const rows = Array.from({ length: 24 }, (_, i) => ({
      time: 1701000000 + i * 60,
      ...(i < 3 || i === 13 ? {} : { value: 100 + i * 0.35 + Math.sin(i * 0.8) * 3 }),
    }));
    const create = (data) => {
      const source = chart.add_series("line", { visible: false });
      source.set_data(data);
      const builtin = ["sma", "ema"].map((name) => ({
        sma: () => chart.add_sma(source, period),
        ema: () => chart.add_ema(source, period),
      })[name]());
      const custom = ["sma", "ema"].map(
        (name) => chart.add_custom_study(`test.trim.${name}`, source)[0]);
      const chained = [chart.add_sma(builtin[1], period), chart.add_sma(custom[1], period)];
      return { source, builtin, custom, chained };
    };
    const study = create(rows);
    const capture = (set) => ({
      builtin: set.builtin.map((handle) => handle.data()),
      custom: set.custom.map((handle) => handle.data()),
      chained: set.chained.map((handle) => handle.data()),
    });
    const initial = capture(study);
    const initialRows = rows.map((row) => ({ ...row }));
    rows[0] = { time: rows[0].time, value: 98.5 };
    study.source.update(rows[0]);
    const corrected = capture(study);
    const fresh = capture(create(rows));
    return { initial, initialRows, corrected, fresh, rows };
  });
  for (const stage of [result.initial, result.corrected]) {
    for (let i = 0; i < 2; i++) {
      expect(stage.builtin[i]).toEqual(stage.custom[i]);
      expect(stage.builtin[i][0].value).toBeDefined();
    }
    expect(stage.chained.every((values) => values.some(({ value }) => value !== undefined))).toBe(true);
  }
  expect(result.initial.builtin[0][0].time).toBe(result.rows[5].time);
  expect(result.initial.builtin[1][0].time).toBe(result.rows[5].time);
  for (const [stage, sourceRows] of [
    [result.initial, result.initialRows],
    [result.corrected, result.rows],
  ]) {
    const ema = new Map();
    const valid = sourceRows.filter((row) => row.value !== undefined);
    let seed;
    for (let i = 0; i < valid.length; i++) {
      if (i === 2) seed = valid.slice(0, 3).reduce((sum, row) => sum + row.value, 0) / 3;
      else if (i > 2) seed += (valid[i].value - seed) / 2;
      if (i >= 2) ema.set(valid[i].time, seed);
    }
    const emaRows = sourceRows.map((row) => ({
      time: row.time, value: ema.get(row.time),
    }));
    const sma = new Map();
    for (let i = 2; i < emaRows.length; i++) {
      const window = emaRows.slice(i - 2, i + 1).map((row) => row.value);
      if (window.every((value) => value !== undefined)) {
        sma.set(emaRows[i].time, window.reduce((sum, value) => sum + value, 0) / 3);
      }
    }
    for (const [chain, expected] of [[stage.chained[0], sma], [stage.chained[1], sma]]) {
      for (const row of chain) {
        const value = expected.get(row.time);
        if (value === undefined) expect(row.value).toBeUndefined();
        else expect(Math.abs(row.value - value)).toBeLessThan(1e-9 * Math.max(1, Math.abs(value)));
      }
    }
  }
  expect(result.corrected).toEqual(result.fresh);
});

test("chained SMA and EMA respect custom warm-up and fault whitespace", async ({ page }) => {
  await page.goto("/?backend=canvas2d");
  await page.waitForFunction(() => window.__chart?.backend?.() !== undefined);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    let broken = false;
    chart.register_custom_study({
      type: "test.chained-whitespace", version: 1, title: "Chained",
      parameters: [], outputs: [{ name: "sma", plot: "line", pane: "price" }],
      init: () => null,
      rebuild: (_state, ctx) => {
        if (broken) throw new Error("source fault");
        for (let i = ctx.from; i < ctx.length; i++) {
          ctx.outputs[0][i - ctx.from] = i < 2 ? NaN
            : (ctx.close[i - 2] + ctx.close[i - 1] + ctx.close[i]) / 3;
        }
      },
    });
    const source = chart.add_series("line");
    const bars = Array.from({ length: 15 }, (_, i) => ({
      time: 1701000000 + i * 60, value: [10, 13, 12, 15, 17, 16, 19, 21, 18, 20, 22, 19, 23, 24, 25][i],
    }));
    source.set_data(bars);
    const custom = chart.add_custom_study("test.chained-whitespace", source)[0];
    const builtin = chart.add_sma(source, 3);
    const pairs = [
      [chart.add_sma(custom, 5), chart.add_sma(builtin, 5)],
      [chart.add_ema(custom, 4), chart.add_ema(builtin, 4)],
    ];
    const snapshot = () => pairs.map(([actual, expected]) => [actual.data(), expected.data()]);
    const stages = [snapshot()];
    source.update({ time: 1701000900, value: 26 });
    stages.push(snapshot());
    source.update({ time: 1701000900, value: 27 });
    stages.push(snapshot());
    source.update({ time: 1701000420, value: 28 });
    stages.push(snapshot());
    broken = true;
    source.update({ time: 1701000960, value: 29 });
    return { stages, fault: pairs[0][0].data() };
  });
  for (const stage of result.stages) {
    for (const [actual, expected] of stage) expect(actual).toEqual(expected);
  }
  expect(result.fault.every(({ value }) => value === undefined)).toBe(true);
});

test("missing update rebuilds every tail and invalid outputs fault", async ({ page }) => {
  await page.goto("/?backend=canvas2d");
  await page.waitForFunction(() => window.__chart?.backend?.() !== undefined);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    const source = chart.add_series("line");
    source.set_data([{ time: 1701000000, value: 4 }]);
    const tails = [];
    const faults = [];
    chart.subscribe_custom_study_fault((event) => faults.push(event));
    chart.register_custom_study({
      type: "test.no-update", version: 1, title: "No update",
      parameters: [], outputs: [{ name: "value", plot: "line", pane: "price" }],
      init: () => null, rebuild: (_state, ctx) => {
        tails.push(ctx.tail);
        ctx.outputs[0].fill(tails.length === 2 ? Infinity : 5);
      },
    });
    const output = chart.add_custom_study("test.no-update", source)[0];
    source.update({ time: 1701000060, value: 5 });
    source.update({ time: 1701000120, value: 6 });
    return { tails, faults, values: output.data(), id: output.id };
  });
  expect(result.tails).toEqual([false, true]);
  expect(result.faults).toEqual([{ binding: result.id, message: "invalid custom study output" }]);
  expect(result.values.every(({ value }) => value === undefined)).toBe(true);
});

test("callback errors fault once; re-entrant chart calls return a typed error", async ({ page }) => {
  await page.goto("/?backend=canvas2d");
  await page.waitForFunction(() => window.__chart?.backend?.() !== undefined);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    const source = chart.add_series("line");
    source.set_data([{ time: 1701000000, value: 1 }, { time: 1701000060, value: 2 }]);
    const faults = [];
    chart.subscribe_custom_study_fault((event) => faults.push(event));
    let calls = 0;
    let reentrant = null;
    const reentrantCalls = [];
    chart.register_custom_study({
      type: "test.fault", version: 1, title: "Fault",
      parameters: [], outputs: [{ name: "signal", plot: "line", pane: "price" }],
      init: () => {
        for (const invoke of [() => chart.series_order(), () => chart.time_scale(), () => source.data()]) {
          try { invoke(); } catch (error) {
            reentrant = { name: error.name, code: error.code };
            reentrantCalls.push(error.code);
          }
        }
        return {};
      },
      rebuild: (_state, ctx) => {
        calls++;
        try { chart.backend(); } catch (error) { reentrant = { name: error.name, code: error.code }; }
        if (calls > 1) throw new Error("study failed");
        ctx.outputs[0].fill(7);
      },
    });
    const output = chart.add_custom_study("test.fault", source)[0];
    source.update({ time: 1701000120, value: 3 });
    source.update({ time: 1701000180, value: 4 });
    return { faults, calls, reentrant, reentrantCalls, values: output.data(), usable: chart.backend(), binding: output.id };
  });
  expect(result.reentrant).toEqual({ name: "AerisChartsError", code: "reentrant_call" });
  expect(result.reentrantCalls).toEqual(Array(3).fill("reentrant_call"));
  expect(result.faults).toEqual([{ binding: result.binding, message: "study failed" }]);
  expect(result.calls).toBe(2);
  expect(result.values.every(({ value }) => value === undefined)).toBe(true);
  expect(result.usable).toBe("canvas2d");
});

test("series pop delivers a custom study fault after the wasm call", async ({ page }) => {
  await page.goto("/?backend=canvas2d");
  await page.waitForFunction(() => window.__chart?.backend?.() !== undefined);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    const source = chart.add_series("line");
    source.set_data([{ time: 1701000000, value: 1 }, { time: 1701000060, value: 2 }]);
    const faults = [];
    chart.subscribe_custom_study_fault((event) => faults.push(event));
    chart.register_custom_study({
      type: "test.pop-fault", version: 1, title: "Pop",
      parameters: [], outputs: [{ name: "signal", plot: "line", pane: "price" }],
      init: () => null,
      rebuild: (_state, ctx) => {
        if (ctx.length === 1) throw new Error("pop failed");
        ctx.outputs[0].fill(1);
      },
    });
    const output = chart.add_custom_study("test.pop-fault", source)[0];
    source.pop();
    return { faults, binding: output.id, values: output.data() };
  });
  expect(result.faults).toEqual([{ binding: result.binding, message: "pop failed" }]);
  expect(result.values).toEqual([]);
});

test("ring drain delivers a custom study fault within the same frame", async ({ page }) => {
  await page.goto("/?backend=canvas2d");
  await page.waitForFunction(() => window.__chart?.backend?.() !== undefined);
  const result = await page.evaluate(async () => {
    const chart = window.__chart;
    const source = chart.add_series("line");
    source.set_data([{ time: 4_000_000_000, value: 1 }]);
    const faults = [];
    chart.subscribe_custom_study_fault((event) => faults.push(event));
    chart.register_custom_study({
      type: "test.ring-fault", version: 1, title: "Ring",
      parameters: [], outputs: [{ name: "signal", plot: "line", pane: "price" }],
      init: () => null,
      rebuild: (_state, ctx) => {
        if (ctx.length > 1) throw new Error("ring failed");
        ctx.outputs[0].fill(1);
      },
    });
    const output = chart.add_custom_study("test.ring-fault", source)[0];
    const layout = {
      data_offset: 64, row_stride: 48, capacity: 8, time_offset: 0,
      open_offset: 8, high_offset: 16, low_offset: 24, close_offset: 32,
      sequence_offset: 40, write_cursor_offset: 0,
    };
    const buffer = new SharedArrayBuffer(64 + 48 * layout.capacity);
    source.set_ring_source(buffer, layout);
    const bytes = new DataView(buffer);
    for (const [offset, value] of [[0, 4_000_000_060], [8, 2], [16, 2], [24, 2], [32, 2]]) {
      bytes.setFloat64(64 + offset, value, true);
    }
    Atomics.store(new Int32Array(buffer), (64 + 40) / 4, 1);
    Atomics.store(new Int32Array(buffer), 0, 1);
    // Isolate the ring drain from repaint's separate wasm calls.
    const repaint = chart.repaint;
    Object.defineProperty(chart, "repaint", { configurable: true, value: () => {} });
    for (let i = 0; i < 10 && source.data().length < 2; i++) {
      await new Promise((resolve) => requestAnimationFrame(resolve));
    }
    // Clearing the ring is another wasm mutation, so freeze the observation first.
    const observed = { faults: [...faults], binding: output.id, sourceRows: source.data().length, values: output.data() };
    Object.defineProperty(chart, "repaint", { configurable: true, value: repaint });
    source.set_ring_source(null);
    return observed;
  });
  expect(result.sourceRows).toBe(2);
  expect(result.faults).toEqual([{ binding: result.binding, message: "ring failed" }]);
  expect(result.values.every(({ value }) => value === undefined)).toBe(true);
});

test("configuring synthetic bars delivers faults before the next chart call", async ({ page }) => {
  await page.goto("/?backend=canvas2d");
  await page.waitForFunction(() => window.__chart?.backend?.() !== undefined);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    const source = chart.add_series("candlestick");
    const options = { kind: "renko_fixed", box_size: 1 };
    chart.configure_synthetic_bar_series(source, options);
    chart.set_synthetic_bar_source(source, [
      { time: 1701000000, open: 100, high: 100, low: 100, close: 100 },
      { time: 1701000060, open: 102, high: 102, low: 102, close: 102 },
    ]);
    const faults = [];
    chart.subscribe_custom_study_fault((event) => faults.push(event));
    chart.register_custom_study({
      type: "test.synthetic-fault", version: 1, title: "Synthetic",
      parameters: [], outputs: [{ name: "signal", plot: "line", pane: "price" }],
      init: () => null,
      rebuild: (_state, ctx) => {
        if (ctx.length === 0) throw new Error("synthetic reconfiguration failed");
        ctx.outputs[0].fill(1);
      },
    });
    const output = chart.add_custom_study("test.synthetic-fault", source)[0];
    const before = [...faults];
    // Reconfiguring preserves the canonical source: an equivalent transform rebuilds the same
    // projection and the study sees its rows, so no fault fires.
    const preserved = source.data().length;
    chart.configure_synthetic_bar_series(source, options);
    const after_same = [...faults];
    // A transform whose box forms no bricks empties the projection, and the study fault is
    // delivered by the configuring call itself. Isolate it from repaint's other wasm calls.
    const repaint = chart.repaint;
    Object.defineProperty(chart, "repaint", { configurable: true, value: () => {} });
    chart.configure_synthetic_bar_series(source, { kind: "renko_fixed", box_size: 1000 });
    Object.defineProperty(chart, "repaint", { configurable: true, value: repaint });
    // Do not call another wasm method (including output.data()) before snapshotting.
    return { before, preserved, after_same, faults: [...faults], binding: output.id };
  });
  expect(result.before).toEqual([]);
  expect(result.preserved).toBe(2);
  expect(result.after_same).toEqual([]);
  expect(result.faults).toEqual([{ binding: result.binding, message: "synthetic reconfiguration failed" }]);
});

test("definitions, parameters, and worker API reject invalid input", async ({ page }) => {
  await page.goto("/?backend=canvas2d");
  await page.waitForFunction(() => window.__chart?.backend?.() !== undefined);
  const result = await page.evaluate(async () => {
    const chart = window.__chart;
    const source = chart.add_series("line");
    const errors = [];
    const definition = {
      type: "test.valid", version: 1, title: "Valid",
      parameters: [{ name: "period", parameter_type: "integer", default: 3, min: 1, max: 10 }],
      outputs: [{ name: "value", plot: "line", pane: "price" }],
      init: () => ({}), rebuild: (_state, ctx) => ctx.outputs[0].fill(1),
    };
    for (const patch of [{ init: undefined }, { rebuild: undefined }, { type: "Bad" }, { outputs: [] },
      { outputs: Array(6).fill(definition.outputs[0]) }]) {
      try { chart.register_custom_study({ ...definition, ...patch }); } catch (error) { errors.push(error.code); }
    }
    chart.register_custom_study(definition);
    for (const params of [{ period: 0 }, { period: 2.5 }, { missing: 2 }]) {
      try { chart.add_custom_study("test.valid", source, params); } catch (error) { errors.push(error.code); }
    }
    const { offscreen_chart } = await import("/dist/aeris_charts_financial.js");
    // Unsupported methods do not access worker state or mutate its chart.
    const worker = Object.create(offscreen_chart.prototype);
    for (const method of ["register_custom_study", "add_custom_study"]) {
      try { worker[method](definition, source); } catch (error) { errors.push(error.code); }
    }
    return { errors, count: chart.series_order().length };
  });
  expect(result.errors).toEqual([...Array(8).fill("invalid_options"), "unsupported", "unsupported"]);
  expect(result.count).toBeGreaterThan(0);
});

test("live offscreen worker rejects custom studies without mutating its chart", async ({ page }) => {
  await page.goto("/?backend=canvas2d");
  const result = await page.evaluate(async () => {
    const worker = new Worker("/offscreen_chart_worker.js", { type: "module" });
    const gpu = new OffscreenCanvas(480, 320);
    const fallback = new OffscreenCanvas(480, 320);
    const receive = () => new Promise((resolve, reject) => {
      const timeout = setTimeout(() => reject(new Error("worker did not respond")), 15_000);
      worker.addEventListener("message", function onMessage(event) {
        worker.removeEventListener("message", onMessage);
        clearTimeout(timeout);
        resolve(event.data);
      });
    });
    try {
      worker.postMessage({
        type: "init", gpu_canvas: gpu, fallback_canvas: fallback,
        width: 480, height: 320, dpr: 1, bars: 4, backend: "canvas2d",
      }, [gpu, fallback]);
      const ready = await receive();
      if (ready.type !== "ready") throw new Error(JSON.stringify(ready));
      worker.postMessage({ type: "custom_study_unsupported" });
      const response = await receive();
      worker.postMessage({ type: "remove" });
      await receive();
      return { response, before: ready.series_ids };
    } finally {
      worker.terminate();
    }
  });
  expect(result.response.errors).toEqual(Array(2).fill({ name: "AerisChartsError", code: "unsupported" }));
  expect(result.response.series_ids).toEqual(result.before);
});

test("V3 import reports pending custom studies and activates after registration", async ({ page }) => {
  await page.goto("/?backend=canvas2d");
  await page.waitForFunction(() => window.__chart?.backend?.() !== undefined);
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const original = window.__chart;
    const definition = {
      type: "test.persist", version: 1, title: "Persistent",
      parameters: [], outputs: [{ name: "value", plot: "line", pane: "price" }],
      init: () => ({}), rebuild: (_state, ctx) => {
        for (let i = ctx.from; i < ctx.length; i++) ctx.outputs[0][i - ctx.from] = ctx.close[i] * 2;
      },
    };
    const source = original.add_series("line");
    source.set_data([{ time: 1701000000, value: 2 }, { time: 1701000060, value: 3 }]);
    original.register_custom_study(definition);
    const output = original.add_custom_study("test.persist", source)[0];
    const state = original.export_state();
    const container = document.createElement("div");
    container.style.cssText = "width:600px;height:400px";
    document.body.append(container);
    const restored = await create_chart(container, { backend: "canvas2d" });
    // The V3 document carries bindings, not market data; recreate the same source identity.
    restored.add_series("line");
    const restoredSource = restored.add_series("line");
    restoredSource.set_data(source.data());
    const pending = restored.import_state(state);
    const before = restored.series_order().find((series) => series.indicator_info()?.kind === "test.persist");
    const pendingValues = before?.data();
    const roundTrip = restored.export_state();
    restored.register_custom_study(definition);
    const after = restored.series_order().find((series) => series.indicator_info()?.kind === "test.persist");
    const values = after?.data();
    const order = restored.series_order().map((series) => ({ id: series.id, kind: series.indicator_info()?.kind }));
    restored.remove();
    container.remove();
    return { schema: state.schema_version, pending, pendingValues, order, sameDefinition: JSON.stringify(roundTrip.indicators) === JSON.stringify(state.indicators), values, original: output.data() };
  });
  expect(result.schema).toBe(3);
  expect(result.pending.unresolved_custom_studies).toHaveLength(1);
  expect(result.pendingValues).toBeDefined();
  expect(result.pendingValues.every(({ value }) => value === undefined)).toBe(true);
  expect(result.sameDefinition).toBe(true);
  expect(result.values).toEqual(result.original);
});

test("SMA, EMA and custom studies retain definitions and values in one layout", async ({ page }) => {
  await page.goto("/?backend=canvas2d");
  await page.waitForFunction(() => window.__chart?.backend?.() !== undefined);
  const result = await page.evaluate(async () => {
    const { create_chart } = await import("/dist/aeris_charts_financial.js");
    const chart = window.__chart;
    const source = chart.add_series("candlestick");
    const rows = Array.from({ length: 40 }, (_, i) => ({
      time: 1701100000 + i * 60,
      open: i === 3 ? 116 : 100 + i,
      high: i === 3 ? 118 : 103 + i,
      low: i === 3 ? 114 : 99 + i,
      close: i === 3 ? 117 : 101 + i,
    }));
    source.set_data(rows);
    const definition = {
      type: "test.cross", version: 1, title: "Cross",
      parameters: [], outputs: [{ name: "doubled", plot: "line", pane: "price" }],
      init: () => ({}), rebuild: (_state, ctx) => {
        for (let i = ctx.from; i < ctx.length; i++) ctx.outputs[0][i - ctx.from] = ctx.close[i] * 2;
      },
    };
    chart.register_custom_study(definition);
    const i2 = chart.add_ema(source, 10);
    const i3 = chart.add_sma(source, 5);
    const custom = chart.add_custom_study("test.cross", source)[0];
    const state = chart.export_state();
    const host = document.createElement("div");
    host.style.cssText = "width:600px;height:400px";
    document.body.append(host);
    const restored = await create_chart(host, { backend: "canvas2d" });
    restored.add_series("line");
    const restoredSource = restored.add_series("candlestick");
    restoredSource.set_data(rows);
    restored.register_custom_study(definition);
    const imported = restored.import_state(state);
    const outputs = restored.series_order();
    const kinds = outputs.map((entry) => entry.indicator_info()?.kind).filter(Boolean);
    const restoredEma = outputs.find((entry) => entry.indicator_info()?.kind === "ema");
    const restoredSma = outputs.find((entry) => entry.indicator_info()?.kind === "sma");
    const restoredCustom = outputs.find((entry) => entry.indicator_info()?.kind === "test.cross");
    const comparison = {
      ema: [i2.data(), restoredEma?.data()],
      sma: [i3.data(), restoredSma?.data()],
      custom: [custom.data(), restoredCustom?.data()],
      styles: [[i2, i3, custom].map((entry) => entry.indicator_info().style),
        [restoredEma, restoredSma, restoredCustom].map((entry) => entry.indicator_info().style)],
      params: [[i2, i3, custom].map((entry) => entry.indicator_info().parameters),
        [restoredEma, restoredSma, restoredCustom].map((entry) => entry.indicator_info().parameters)],
    };
    restored.remove();
    host.remove();
    return { schema: state.schema_version, imported, kinds, comparison };
  });
  expect(result.schema).toBe(3);
  expect(result.imported.unresolved_custom_studies).toEqual([]);
  expect(result.kinds).toContain("ema");
  expect(result.kinds).toContain("sma");
  expect(result.imported.skipped_indicators).toEqual([]);
  expect(result.kinds).toContain("test.cross");
  for (const [left, right] of Object.values(result.comparison)) expect(right).toEqual(left);
});
