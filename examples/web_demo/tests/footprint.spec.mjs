import { test, expect } from "@playwright/test";

async function open_chart(page, backend = "canvas2d") {
  await page.goto(`/?runtimeTest=presentedFrame&backend=${backend}&forceFallbackAdapter=1`);
  await page.waitForFunction((expected) => window.__chart?.backend?.() === expected, backend);
}

test("tick-driven footprint API preserves delta path, POC, and stacked imbalances", async ({ page }) => {
  await open_chart(page);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    chart.remove_series(window.__main);
    const footprint = chart.add_series("footprint", {
      tick_size: 1,
      interval_seconds: 60,
      imbalance_ratio: 3,
      imbalance_minimum_volume: 20,
      stacked_imbalance_levels: 2,
      font_size: 9,
      cell_mode: "bid_ask_profile",
      price_line_visible: false,
      last_value_visible: false,
    });
    const second = Math.floor(window.__data[0].time / 60) * 60;
    const micros = second * 1_000_000;
    footprint.set_trades([
      { timestamp_micros: micros + 1, price: 100, volume: 10, aggressor: "sell", session_id: 1 },
      { timestamp_micros: micros + 2, price: 101, volume: 40, aggressor: "buy", session_id: 1 },
      { timestamp_micros: micros + 3, price: 101, volume: 10, aggressor: "sell", session_id: 1 },
      { timestamp_micros: micros + 4, price: 102, volume: 50, aggressor: "buy", session_id: 1 },
      // Mean reversion proves extrema come from the tick path, not final delta.
      { timestamp_micros: micros + 5, price: 102, volume: 80, aggressor: "sell", session_id: 1 },
    ]);
    chart.time_scale().fit_content();
    chart.time_scale().apply_options({ bar_spacing: 100 });
    const first = footprint.footprint_bar(0);
    const generic_set_error = (() => {
      try {
        footprint.set_data([{ time: second, open: 1, high: 2, low: 0, close: 1 }]);
        return null;
      } catch (error) {
        return { code: error.code, message: error.message };
      }
    })();
    const tip = footprint.update_trade({
      timestamp_micros: micros + 6,
      price: 101,
      volume: 5,
      aggressor: "buy",
      session_id: 1,
    });
    const historical = footprint.update_trade({
      timestamp_micros: micros + 3,
      price: 101,
      volume: 2,
      aggressor: "buy",
      sequence: 1,
      session_id: 1,
    });
    const final = footprint.footprint_bar(0);
    return {
      type: footprint.series_type(),
      options: footprint.options(),
      first,
      final,
      bars: footprint.footprint_bars().length,
      tip,
      historical,
      generic_set_error,
    };
  });

  expect(result.type).toBe("footprint");
  // Order-flow palette: buys in `--positive`, sells in `--negative`, the POC in `--warning`.
  for (const key of ["ask_color", "positive_delta_color", "stacked_ask_color"]) {
    expect(result.options[key]).toBe("#55b891");
  }
  for (const key of ["bid_color", "negative_delta_color", "stacked_bid_color"]) {
    expect(result.options[key]).toBe("#b95d6f");
  }
  expect(result.options.poc_color).toBe("#e8c51a");
  expect(result.options.show_bar_summary).toBe(true);
  expect(result.bars).toBe(1);
  expect(result.first).toMatchObject({
    logical_index: 0,
    bid_volume: 100,
    ask_volume: 90,
    total_volume: 190,
    delta: -10,
    max_delta: 70,
    min_delta: -10,
    poc_price: 102,
  });
  expect(result.first.levels.filter((level) => level.stacked_ask_imbalance).map((level) => level.price))
    .toEqual([101, 102]);
  expect(result.tip).toBe("tip");
  expect(result.historical).toBe("historical");
  expect(result.final.delta).toBe(-3);
  expect(result.final.max_delta).toBe(72);
  expect(result.final.min_delta).toBe(-10);
  expect(result.generic_set_error).toMatchObject({ code: "unsupported_operation" });

  const screenshot = await page.screenshot();
  expect(screenshot.byteLength).toBeGreaterThan(10_000);
});

test("fit_viewport reopens the footprint view on autoscale", async ({ page }) => {
  await open_chart(page);
  const view = await page.evaluate(() => {
    const chart = window.__chart;
    chart.remove_series(window.__main);
    const footprint = chart.add_series("footprint", {
      tick_size: 1,
      interval_seconds: 60,
      price_line_visible: false,
      last_value_visible: false,
    });
    const micros = Math.floor(window.__data[0].time / 60) * 60 * 1_000_000;
    footprint.set_trades([
      { timestamp_micros: micros + 1, price: 100, volume: 30, aggressor: "sell" },
      { timestamp_micros: micros + 2, price: 101, volume: 120, aggressor: "buy" },
    ]);
    chart.time_scale().apply_options({ bar_spacing: 600 });
    footprint.price_scale().apply_options({ auto_scale: false });
    footprint.fit_viewport();
    return {
      spacing: chart.wasm.bar_spacing(),
      auto_scale: footprint.price_scale().options().auto_scale,
    };
  });
  expect(view).toEqual({ spacing: 104, auto_scale: true });
});

test("panning a dense footprint reuses cached WebGPU text runs", async ({ page }) => {
  await page.goto("/?forceFallbackAdapter=1&feature=footprint");
  await page.waitForFunction(() => window.__demo_catalogs?.series.active_id() === "footprint" && window.__chart?.backend?.() === "webgpu");
  const frames = () => page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  const cache = () => page.evaluate(() => JSON.parse(window.__chart.wasm.text_cache_debug()));
  const pan = async (positions) => {
    for (const position of positions) {
      await page.evaluate((value) => window.__chart.time_scale().scroll_to_position(value, false), position);
      await frames();
    }
  };
  const outbound = Array.from({ length: 12 }, (_, index) => -index * 2);
  await pan(outbound);
  const warmed = await cache();
  // One footprint frame prints more distinct numbers than a label-scale cache would hold.
  expect(warmed.entries, "the dense frame's runs stay cached").toBeGreaterThan(256);
  await pan([...outbound].reverse());
  await pan(outbound);
  const revisited = await cache();
  expect(
    revisited.rasterizations - warmed.rasterizations,
    "revisiting already-painted bars must not re-rasterize their numbers",
  ).toBeLessThan(outbound.length * 4);
});

test("footprint shared-frame semantics execute through WebGPU", async ({ page }) => {
  await open_chart(page, "webgpu");
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    chart.remove_series(window.__main);
    const footprint = chart.add_series("footprint", {
      tick_size: 0.25,
      interval_seconds: 60,
      cell_mode: "delta_profile",
    });
    const second = Math.floor(window.__data[0].time / 60) * 60;
    const micros = second * 1_000_000;
    footprint.set_trades([
      { timestamp_micros: micros + 1, price: 100, volume: 9, aggressor: "buy" },
      { timestamp_micros: micros + 2, price: 100.25, volume: 4, aggressor: "sell" },
    ]);
    chart.time_scale().fit_content();
    chart.time_scale().apply_options({ bar_spacing: 100 });
    return { backend: chart.backend(), bar: footprint.footprint_bar(0) };
  });
  expect(result.backend).toBe("webgpu");
  expect(result.bar).toMatchObject({ logical_index: 0, total_volume: 13, delta: 5, max_delta: 9, min_delta: 0 });
  const screenshot = await page.screenshot();
  expect(screenshot.byteLength).toBeGreaterThan(10_000);
});

for (const backend of ["canvas2d", "webgpu"]) {
  test(`every footprint cell mode paints distinct pixels from one tape (${backend})`, async ({ page }) => {
    await open_chart(page, backend);
    const modes = ["volume_profile", "bid_ask_profile", "delta_profile", "delta_volume_split", "bid_ask_box", "volume_box"];
    await page.evaluate(() => {
      const chart = window.__chart;
      chart.remove_series(window.__main);
      window.__footprint = chart.add_series("footprint", {
        tick_size: 1,
        interval_seconds: 60,
        imbalance_ratio: 3,
        imbalance_minimum_volume: 5,
        price_line_visible: false,
        last_value_visible: false,
      });
      const micros = Math.floor(window.__data[0].time / 60) * 60 * 1_000_000;
      window.__footprint.set_trades([
        { timestamp_micros: micros + 1, price: 100, volume: 30, aggressor: "sell" },
        { timestamp_micros: micros + 2, price: 100, volume: 6, aggressor: "buy" },
        { timestamp_micros: micros + 3, price: 101, volume: 12, aggressor: "buy" },
        { timestamp_micros: micros + 4, price: 101, volume: 40, aggressor: "sell" },
        { timestamp_micros: micros + 5, price: 102, volume: 45, aggressor: "buy" },
        { timestamp_micros: micros + 6, price: 102, volume: 5, aggressor: "sell" },
      ]);
      chart.time_scale().fit_content();
      chart.time_scale().apply_options({ bar_spacing: 160 });
    });
    const frames = [];
    for (const mode of modes) {
      const frame = await page.evaluate(async (cell_mode) => {
        window.__footprint.apply_options({ cell_mode });
        await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        return {
          backend: window.__chart.backend(),
          mode: window.__footprint.options().cell_mode,
          image: window.__chart.take_screenshot().toDataURL("image/png"),
        };
      }, mode);
      expect(frame.backend).toBe(backend);
      expect(frame.mode).toBe(mode);
      frames.push(frame.image);
    }
    expect(new Set(frames).size, "each cell mode renders its own geometry").toBe(modes.length);
  });
}

for (const backend of ["canvas2d", "webgpu"]) {
  test(`OHLC-only history draws placeholder clusters in every cell mode (${backend})`, async ({ page }) => {
    await open_chart(page, backend);
    const modes = ["volume_profile", "bid_ask_profile", "delta_profile", "delta_volume_split", "bid_ask_box", "volume_box"];
    // The tape covers only the newest candle; every older candle has OHLC and no order flow.
    const tick = await page.evaluate(() => {
      const chart = window.__chart;
      const bars = window.__data;
      const last = bars[bars.length - 1];
      const tick = 0.5;
      window.__footprint = chart.add_series("footprint", {
        price_scale_id: window.__main.price_scale_id(),
        tick_size: tick,
        interval_seconds: bars[1].time - bars[0].time,
        price_line_visible: false,
        last_value_visible: false,
      });
      const micros = last.time * 1_000_000;
      const price = Math.round(Math.round(last.close / tick) * tick * 1e6) / 1e6;
      window.__footprint.set_trades([
        { timestamp_micros: micros + 1, price, volume: 30, aggressor: "sell" },
        { timestamp_micros: micros + 2, price, volume: 40, aggressor: "buy" },
        { timestamp_micros: micros + 3, price: price + tick, volume: 12, aggressor: "buy" },
      ]);
      window.__main.apply_options({ visible: false });
      chart.time_scale().apply_options({ bar_spacing: 120 });
      chart.time_scale().scroll_to_real_time();
      return tick;
    });
    expect(tick).toBe(0.5);
    const capture = () => page.evaluate(async () => {
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      return { backend: window.__chart.backend(), image: window.__chart.take_screenshot().toDataURL("image/png") };
    });
    const bare = await capture();
    await page.evaluate(() => window.__footprint.set_history_series(window.__main));
    const frames = new Set([bare.image]);
    for (const mode of modes) {
      await page.evaluate((cell_mode) => window.__footprint.apply_options({ cell_mode }), mode);
      const frame = await capture();
      expect(frame.backend).toBe(backend);
      frames.add(frame.image);
    }
    expect(frames.size, "history placeholders paint, and differ per mode").toBe(modes.length + 1);
    const detached = await page.evaluate(() => {
      window.__footprint.set_history_series(null);
      try {
        window.__footprint.set_history_series(window.__footprint);
        return null;
      } catch (error) {
        return error.code;
      }
    });
    expect(detached).toBe("invalid_options");
  });
}

test("typed footprint columns reject off-grid data without replacing accepted bars", async ({ page }) => {
  await open_chart(page);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    const footprint = chart.add_series("footprint", { tick_size: 0.25, interval_seconds: 60 });
    const second = Math.floor(window.__data[0].time / 60) * 60;
    const columns = (price) => ({
      timestamps_micros: new Float64Array([second * 1_000_000 + 1]),
      prices: new Float64Array([price]),
      volumes: new Float64Array([4]),
      aggressors: new Uint8Array([1]),
      bids: new Float64Array([NaN]),
      asks: new Float64Array([NaN]),
      sequences: new Float64Array([NaN]),
      trade_ids: new Float64Array([NaN]),
      conditions: new Uint32Array([0]),
      session_ids: new Float64Array([1]),
    });
    footprint.set_trades_typed(columns(100.25));
    const before = footprint.footprint_bars();
    let error = null;
    try {
      footprint.set_trades_typed(columns(100.30));
    } catch (caught) {
      error = { code: caught.code, message: caught.message };
    }
    return { before, after: footprint.footprint_bars(), error };
  });
  expect(result.error).toMatchObject({ code: "invalid_data" });
  expect(result.error.message).toContain("tick_size");
  expect(result.after).toEqual(result.before);
});

test("footprint validation rejects malformed aggressors and infinities atomically", async ({ page }) => {
  await open_chart(page);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    const footprint = chart.add_series("footprint", { tick_size: 0.25, interval_seconds: 60 });
    const second = Math.floor(window.__data[0].time / 60) * 60;
    const columns = (aggressor = 1, bid = Number.NaN) => ({
      timestamps_micros: new Float64Array([second * 1_000_000 + 1]),
      prices: new Float64Array([100.25]),
      volumes: new Float64Array([4]),
      aggressors: new Uint8Array([aggressor]),
      bids: new Float64Array([bid]),
      asks: new Float64Array([Number.NaN]),
      sequences: new Float64Array([Number.NaN]),
      trade_ids: new Float64Array([1]),
      conditions: new Uint32Array([0]),
      session_ids: new Float64Array([1]),
    });
    footprint.set_trades_typed(columns());
    const before = footprint.footprint_bars();
    const errors = [];
    for (const invalid of [columns(9), columns(1, Number.POSITIVE_INFINITY)]) {
      try {
        footprint.set_trades_typed(invalid);
      } catch (error) {
        errors.push({ code: error.code, message: error.message });
      }
    }
    try {
      footprint.update_trade({
        timestamp_micros: second * 1_000_000 + 2,
        price: 100.25,
        volume: 1,
        aggressor: "crossed",
      });
    } catch (error) {
      errors.push({ code: error.code, message: error.message });
    }
    return { before, after: footprint.footprint_bars(), errors };
  });
  expect(result.errors).toHaveLength(3);
  expect(result.errors.every((error) => error.code === "invalid_data")).toBe(true);
  expect(result.errors[0].message).toContain("index 0");
  expect(result.errors[0].message).toContain("aggressor");
  expect(result.errors[1].message).toContain("infinity");
  expect(result.errors[2].message).toContain("aggressor");
  expect(result.after).toEqual(result.before);
});

test("historical correction batches and session replacements use final canonical truth", async ({ page }) => {
  await open_chart(page);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    const footprint = chart.add_series("footprint", { tick_size: 1, interval_seconds: 60 });
    const second = Math.floor(window.__data[0].time / 60) * 60;
    const micros = second * 1_000_000;
    footprint.set_trades([
      { timestamp_micros: micros + 1, price: 100, volume: 4, aggressor: "buy", trade_id: 1, session_id: 1 },
      { timestamp_micros: micros + 2, price: 101, volume: 2, aggressor: "sell", trade_id: 2, session_id: 1 },
    ]);
    const batch = footprint.update_trades([
      { timestamp_micros: micros + 1, price: 100, volume: 6, aggressor: "sell", trade_id: 1, session_id: 2 },
      { timestamp_micros: micros + 2, price: 101, volume: 3, aggressor: "buy", trade_id: 2, session_id: 2 },
    ]);
    return { batch, bars: footprint.footprint_bars() };
  });
  expect(result.batch).toBe("historical");
  expect(result.bars).toHaveLength(1);
  expect(result.bars[0]).toMatchObject({ session_id: 2, bid_volume: 6, ask_volume: 3, delta: -3 });
});

test("non-time footprint bars use the sequence axis and round-trip construction options", async ({ page }) => {
  await open_chart(page);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    chart.remove_series(window.__main);
    const second = Math.floor(window.__data[0].time / 60) * 60;
    const micros = second * 1_000_000;
    const trades = [
      { timestamp_micros: micros + 1, price: 100, volume: 3, aggressor: "buy", session_id: 1 },
      { timestamp_micros: micros + 2, price: 101, volume: 2, aggressor: "sell", session_id: 1 },
      { timestamp_micros: micros + 3, price: 102, volume: 4, aggressor: "buy", session_id: 1 },
      { timestamp_micros: micros + 4, price: 103, volume: 1, aggressor: "sell", session_id: 1 },
    ];
    const read = (options) => {
      const series = chart.add_series("footprint", options);
      series.set_trades(trades);
      const snapshot = {
        bars: series.footprint_bars(),
        options: series.options(),
        data_times: series.data().map((point) => point.time),
        snapshot_time: chart.value_snapshot(1).find((entry) => entry.series_id === series.id)?.time,
      };
      chart.remove_series(series);
      return snapshot;
    };
    return {
      trade: read({ tick_size: 1, bar_type: "trades", trades_per_bar: 2 }),
      volume: read({ tick_size: 1, bar_type: "volume", volume_per_bar: 5 }),
      range: read({ tick_size: 1, bar_type: "range", range_ticks: 2 }),
      first_open: micros + 1,
    };
  });

  expect(result.trade.bars).toHaveLength(2);
  expect(result.volume.bars).toHaveLength(2);
  expect(result.range.bars).toHaveLength(2);
  expect(result.trade.bars.map((bar) => bar.logical_index)).toEqual([0, 1]);
  expect(result.volume.bars.map((bar) => bar.logical_index)).toEqual([0, 1]);
  expect(result.range.bars.map((bar) => bar.logical_index)).toEqual([0, 1]);
  expect(result.trade.options).toMatchObject({ bar_type: "trades", trades_per_bar: 2 });
  expect(result.volume.options).toMatchObject({ bar_type: "volume", volume_per_bar: 5 });
  expect(result.range.options).toMatchObject({ bar_type: "range", range_ticks: 2 });
  expect(result.trade.data_times[0]).toBe(Math.floor(result.first_open / 1_000_000));
  expect(result.trade.snapshot_time).toBe(Math.floor(result.first_open / 1_000_000));
  expect(result.trade.bars[0].start_timestamp_micros).toBe(result.first_open);
});

test("ordinary candles consume one canonical non-time trade stream", async ({ page }) => {
  await open_chart(page);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    chart.remove_series(window.__main);
    const candles = chart.add_series("candlestick");
    const scalar = chart.add_series("line");
    const stream = chart.add_trade_stream("CME:ES:browser", {
      tick_size: 1,
      bar_type: "trades",
      trades_per_bar: 2,
    });
    let scalar_error = "";
    try {
      chart.bind_trade_bar_series_to_stream(scalar, stream);
    } catch (error) {
      scalar_error = String(error);
    }
    chart.bind_trade_bar_series_to_stream(candles, stream);
    const second = Math.floor(window.__data[0].time / 60) * 60;
    const micros = second * 1_000_000;
    chart.set_trade_stream_trades(stream, [
      { timestamp_micros: micros + 1, price: 100, volume: 1, aggressor: "buy" },
      { timestamp_micros: micros + 2, price: 102, volume: 1, aggressor: "sell" },
      { timestamp_micros: micros + 3, price: 101, volume: 1, aggressor: "buy" },
    ]);
    const before = candles.data();
    const update = chart.update_trade_stream_trades(stream, [
      { timestamp_micros: micros + 4, price: 103, volume: 1, aggressor: "buy" },
    ]);
    return {
      before,
      after: candles.data(),
      update,
      stats: chart.trade_stream_stats(stream),
      snapshots: [chart.value_snapshot(0), chart.value_snapshot(1)],
      scalar_error,
    };
  });

  expect(result.before.map(({ open, high, low, close }) => ({ open, high, low, close }))).toEqual([
    { open: 100, high: 102, low: 100, close: 102 },
    { open: 101, high: 101, low: 101, close: 101 },
  ]);
  expect(result.after[1]).toMatchObject({ open: 101, high: 103, low: 101, close: 103 });
  expect(result.update).toBe("tip");
  expect(result.stats).toMatchObject({ dependent_count: 1, dependent_incremental_updates: 1 });
  expect(result.snapshots).toHaveLength(2);
  expect(result.scalar_error).toContain("candlestick or bar");
});

test("trade replay clock masks retained future events and reports seek work", async ({ page }) => {
  await open_chart(page);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    chart.remove_series(window.__main);
    const candles = chart.add_series("candlestick");
    const reference = chart.add_series("line");
    reference.apply_options({ line_type: "stepped", title: "Weekly fundamentals" });
    const footprint = chart.add_series("footprint", {
      tick_size: 1,
      bar_type: "time",
      interval_seconds: 1,
    });
    const stream = chart.add_trade_stream("CME:ES:replay-browser", {
      tick_size: 1,
      bar_type: "time",
      interval_seconds: 1,
    });
    chart.bind_footprint_series_to_stream(footprint, stream);
    chart.bind_trade_bar_series_to_stream(candles, stream);
    const micros = Math.floor(window.__data[0].time) * 1_000_000;
    const second = Math.floor(micros / 1_000_000);
    reference.set_data([
      { time: second, value: 10 },
      { time: second + 1, value: 20 },
      { time: second + 2, value: 30 },
    ]);
    chart.set_trade_stream_trades(stream, [1, 1_000_001, 2_000_001].map((offset, index) => ({
      timestamp_micros: micros + offset,
      price: 100 + index,
      volume: 1,
      aggressor: "buy",
    })));
    const backward = chart.set_replay_clock_micros(micros + 1);
    const masked = { candles: candles.data(), bars: footprint.footprint_bars(), reference: reference.data() };
    chart.update_trade_stream_trades(stream, [{
      timestamp_micros: micros + 3_000_001,
      price: 103,
      volume: 1,
      aggressor: "buy",
    }]);
    const still_masked = candles.data().length;
    const forward = chart.set_replay_clock_micros(micros + 3_000_001);
    return {
      backward,
      masked,
      still_masked,
      forward,
      visible: candles.data(),
      reference: reference.data(),
      clock: chart.replay_clock_micros(),
    };
  });

  expect(result.backward).toMatchObject({ stream_count: 1, visible_trades: 1, rebuilt_trades: 1 });
  expect(result.masked.candles).toHaveLength(1);
  expect(result.masked.bars).toHaveLength(1);
  expect(result.masked.reference).toHaveLength(1);
  expect(result.still_masked).toBe(1);
  expect(result.forward).toMatchObject({ visible_trades: 4, rebuilt_trades: 0, incremental_trades: 3 });
  expect(result.visible).toHaveLength(4);
  expect(result.reference).toHaveLength(3);
  expect(result.clock).toBe(result.forward.clock_micros);
});

test("synthetic price-action charts share the logical sequence and replay clock", async ({ page }) => {
  await open_chart(page);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    chart.remove_series(window.__main);
    const series = chart.add_series("candlestick");
    const start = Math.floor(window.__data[0].time);
    const rows = (values, spread = 0) => values.map((close, index) => ({
      time: start + index,
      open: close,
      high: close + spread,
      low: close - spread,
      close,
    }));
    const read = (options, data) => {
      chart.configure_synthetic_bar_series(series, options);
      chart.set_synthetic_bar_source(series, data);
      return series.data().map(({ open, high, low, close }) => ({ open, high, low, close }));
    };
    const renko = read({ kind: "renko_fixed", box_size: 1 }, rows([100, 103.2, 102.1, 100.8]));
    chart.update_synthetic_bar_source(series, {
      time: start + 4,
      open: 105,
      high: 105,
      low: 105,
      close: 105,
    });
    const renko_updated = series.data();
    const atr = read({ kind: "renko_atr", period: 3 }, rows([100, 101, 102, 105], 0.5));
    const line_break = read({ kind: "line_break", lines: 3 }, rows([100, 101, 102, 101.5, 99]));
    const kagi = read({ kind: "kagi", reversal_size: 2 }, rows([100, 103, 104, 103, 101.5, 99]));
    const point_and_figure = read(
      { kind: "point_and_figure", box_size: 1, reversal_boxes: 3 },
      rows([100, 104.2, 102, 100.5, 103.8]),
    );
    chart.configure_synthetic_bar_series(series, { kind: "renko_fixed", box_size: 1 });
    chart.set_synthetic_bar_source(series, rows([100, 103, 99]));
    chart.set_replay_clock_micros((start + 1) * 1_000_000);
    const replay_masked = series.data().length;
    chart.set_replay_clock_micros(null);
    let second_error = "";
    try {
      const second = chart.add_series("candlestick");
      chart.configure_synthetic_bar_series(second, { kind: "line_break", lines: 3 });
    } catch (error) {
      second_error = String(error);
    }
    return {
      renko,
      renko_updated_length: renko_updated.length,
      renko_updated_close: renko_updated.at(-1)?.close,
      atr,
      line_break,
      kagi,
      point_and_figure,
      replay_masked,
      second_error,
    };
  });

  expect(result.renko.map(({ open, close }) => ({ open, close }))).toEqual([
    { open: 100, close: 101 },
    { open: 101, close: 102 },
    { open: 102, close: 103 },
    { open: 102, close: 101 },
  ]);
  expect(result.renko_updated_length).toBe(7);
  expect(result.renko_updated_close).toBe(105);
  expect(result.atr).toHaveLength(1);
  expect(result.line_break.map(({ close }) => close)).toEqual([100, 101, 102, 99]);
  expect(result.kagi.map(({ open, close }) => ({ open, close }))).toEqual([
    { open: 100, close: 104 },
    { open: 104, close: 99 },
  ]);
  expect(result.point_and_figure.map(({ open, close }) => ({ open, close }))).toEqual([
    { open: 100, close: 104 },
    { open: 103, close: 101 },
  ]);
  expect(result.replay_masked).toBe(3);
  expect(result.second_error).toContain("one independent non-time bar sequence");
});

test("failed footprint creation leaves engine order, handles, scale membership, and notifications unchanged", async ({ page }) => {
  await open_chart(page);
  const result = await page.evaluate(() => {
    const chart = window.__chart;
    const before = {
      handles: chart.series_order().map((series) => series.id),
      snapshots: chart.value_snapshot().map((entry) => entry.series_id),
    };
    const added = [];
    chart.subscribe_series_added((event) => added.push(event.series.id));
    let failure = null;
    try {
      chart.add_series("footprint", { price_scale_id: "footprint-dedicated", tick_size: 0.25 });
    } catch (error) {
      failure = { code: error.code, message: error.message };
    }
    const rejected = {
      handles: chart.series_order().map((series) => series.id),
      snapshots: chart.value_snapshot().map((entry) => entry.series_id),
      added: [...added],
      scales: chart.price_scales().map((scale) => ({ id: scale.id, series_ids: scale.series_ids })),
    };
    chart.add_price_scale({ id: "footprint-dedicated", side: "right" });
    const footprint = chart.add_series("footprint", {
      price_scale_id: "footprint-dedicated",
      tick_size: 0.25,
    });
    return {
      before,
      failure,
      rejected,
      accepted: {
        id: footprint.id,
        scale_id: footprint.price_scale_id(),
        added,
        members: chart.price_scales().find((scale) => scale.id === "footprint-dedicated")?.series_ids,
      },
    };
  });
  expect(result.failure).toMatchObject({ code: "invalid_options" });
  expect(result.rejected.handles).toEqual(result.before.handles);
  expect(result.rejected.snapshots).toEqual(result.before.snapshots);
  expect(result.rejected.added).toEqual([]);
  expect(result.rejected.scales.some((scale) => scale.id === "footprint-dedicated")).toBe(false);
  expect(result.accepted.scale_id).toBe("footprint-dedicated");
  expect(result.accepted.added).toEqual([result.accepted.id]);
  expect(result.accepted.members).toEqual([result.accepted.id]);
});
