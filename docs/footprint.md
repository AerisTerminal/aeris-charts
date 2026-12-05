# Footprint / Numbers Bars Design

This document is the durable design contract for GitHub issue #23. It describes the tick-truth
model that Aeris Charts uses for professional footprint series. `architecture.md` remains the
authority for crate ownership and dependency direction.

## 1. Trade event and ordering model

A footprint series ingests trades, never synthetic OHLC clusters. Each event carries:

- a signed Unix timestamp at microsecond resolution;
- tick-aligned price and positive volume;
- host-provided aggressor side (`buy`, `sell`, or `unknown`);
- optional contemporaneous bid and ask;
- optional provider sequence and stable trade ID;
- opaque condition bits for later microstructure extensions; and
- an optional host-defined session ID.

Microseconds preserve exchange ordering while remaining exactly representable for contemporary
dates in JavaScript numbers. The browser boundary rejects unsafe integers. Equal timestamps sort by
provider sequence, then stable input order. A trade ID makes replay idempotent and permits a provider
correction to replace the prior event. A batch containing the same trade ID twice is rejected
atomically rather than choosing an undocumented winner.

The retained trade tape is authoritative. Derived bars may be discarded and rebuilt. Tip events use
an incremental path. A late event or correction is inserted in canonical order; the shipped path
rebuilds the complete retained series once and reports that work. It never patches final bar totals
while leaving the Max/Min Delta path stale. A measured suffix-checkpoint path may replace that full
reconstruction later without changing the public result.

Prices must lie on the configured integer tick grid. Aeris rejects off-grid data rather than
rounding financial truth silently. Volume is finite and positive. A session-ID change closes the
current bar and resets session cumulative delta.

## 2. Aggressor-side classification

Classification is deterministic and ordered by authority:

1. A host-provided `buy` or `sell` side is accepted as authoritative.
2. For `unknown`, a trade at or above the supplied ask is a buy; at or below the supplied bid it is
   a sell.
3. Otherwise the tick rule compares with the previous canonical trade: higher is buy, lower is
   sell, and an unchanged price carries the previous classified side.
4. If none of those rules resolves the event, it remains unknown.

Unknown volume contributes to price-level, bar, and POC total volume, but not bid volume, ask volume,
delta, imbalance, or cumulative delta. Aeris never guesses a side merely to make a cluster look
complete. Historical reconstruction reruns classification in canonical event order, so inserting a
late event can correctly change the classification of later ambiguous events.

## 3. Aggregation and accounting

The aggregation model supports aligned time bars, fixed trade-count bars, whole-trade volume bars,
and tick-grid range bars. A trade is never split to hit an exact volume or range threshold. A new session always starts a new
bar. Time bars retain their whole-second display projection; trade-count, volume, and range bars
are chart-integrated through a chart-local logical row key and an engine-owned sequence sidecar.
That sidecar carries each bar's full-resolution open/close microsecond bounds for labels, crosshair,
and visible-range lookup, so several bars in one second are never assigned false timestamps.
`BarSequenceMapping` provides deterministic anchor rebasing when a sequence is prepended or rebuilt.
The chart retires the sidecar when its last non-time footprint and dependent are removed, so a
later time-only series cannot inherit stale logical labels.
Non-time tip updates replace only the affected suffix and keep derived dependents on the same
logical row keys; capped series use the full path when retention can shift the prefix.
Chart value snapshots and series queries expose the corresponding UTC-second label instead of the
internal row key.
Incremental replay and release performance evidence remain part of the B5 performance exit.

Each bar retains OHLC, bid/ask/unknown/total volume, trade count, final delta, delta percentage,
session cumulative delta, and sorted price levels. Each level retains bid, ask, unknown, total, and delta. Trades are
validated against the instrument `tick_size`; canonical level identity is
`round(price / tick_size)`, avoiding repeated floating-point price comparisons.
`ticks_per_row` (default 1) groups adjacent levels only for presentation; a displayed row's
price is the lowest tick of its group, while canonical levels and bar OHLC keep exact tick prices.

Running bar delta begins at zero. Each classified buy adds volume and each classified sell subtracts
volume. Max Delta is the highest running value observed after each event (including initial zero);
Min Delta is the lowest. They are retained during live aggregation and recomputed from the tape after
historical mutation. Final delta is not used to approximate either extreme.

POC is the level with maximum total volume. Ties select the level nearest the bar close, then the
lower level. This rule is stable across live and historical construction.

The professional diagonal imbalance rule compares:

- ask at level `p` against bid at `p - 1 tick`; and
- bid at level `p` against ask at `p + 1 tick`.

The dominant side must meet the configured minimum volume and the configured ratio. Zero opposite
volume qualifies once the minimum is met. Missing intermediate levels break a stack. Every member of
an adjacent run at least `consecutive_levels` long is marked as a stacked bid or ask imbalance.
Horizontal and alternative imbalance modes are visual projections only; they cannot alter the stored
bid/ask truth.

The visual aggregation mode is independent of bar construction: hosts pick one of six cell modes
from the same data without rebuilding the tape. Every mode is painted by the shared frame
(`cell_mode`) beside a thin OHLC candle of the bar:

| Mode | Candle | Row presentation | POC |
| --- | --- | --- | --- |
| `volume_profile` | left | Total volume printed over a histogram proportional to the bar's peak row, tinted by the row's net delta sign. | filled |
| `bid_ask_profile` (default) | centered | Bid number and histogram on the left growing away from the candle, ask on the right, one scale for both sides. | edge badges |
| `delta_profile` | left | Signed delta over a histogram proportional to the bar's largest absolute delta, tinted by sign. | right-edge badge |
| `delta_volume_split` | centered | Delta histogram and signed value on the left, total-volume histogram and value on the right. | edge badges |
| `bid_ask_box` | centered | The bid/ask layout as uniform full-width boxes whose shade climbs with volume; an empty side is the neutral tile. | edge badges |
| `volume_box` | left | The volume layout as uniform full-width boxes tinted by net delta, shaded by volume. | filled |

Edge badges are solid `poc_color` stripes, 3 CSS px wide, attached to the outer end of the POC row's bar on each side (or just past its number when the number reaches farther), so a badge always touches what it marks: both sides in dual-column modes and the bar's end in `delta_profile`. A bar that fills its column takes the badge inside its end. Badges never cross the candle or the numbers. Imbalanced bid/ask
sides use the imbalance tint (a stacked run takes the opaque stacked color on its proportional bar) and print in the strong
weight; the single- and split-column modes print imbalanced rows in the strong weight. Every mode
keeps the same LOD rules and bar summary.

### OHLC-only history

A tape usually covers less history than the host's candles. `set_footprint_history_series`
(TypeScript `footprint_series_api.set_history_series`) links a candlestick or bar series, normally
the hidden primary, to the footprint. Each visible row of that series whose logical slot has no
footprint bar is presented as a placeholder cluster in the active mode: the candle, plus one row per
display row from the bar's low to its high, every column a neutral tile printing a muted `—`, and a
`Δ —` / `V —` summary. Placeholders never mark a POC, never infer order flow, and never enter
footprint queries. Rows outside the pane are skipped, and a placeholder spanning more than 512
display rows draws one tile per column. Autoscale includes the linked series' visible range, and
an OHLC change to it repaints the footprint layer.

### Shared chart tape

`ChartEngine::add_trade_stream` creates one bounded stream keyed by a host instrument identity.
The stream owns classification, canonical ordering, corrections, retention, and a monotonic revision;
footprints and trade-bound candlestick or bar series bind to that identity rather than retaining a
second provider-event tape. Cumulative delta, delta histograms, big trades, and auction markers are
no longer engine indicators: Aeris Script derives them on the platform side from the per-bar
buy/sell volume, delta, footprint and tape it already provides. `reconfigure_order_flow_presentation`
applies row size, imbalance and display changes to the existing footprint without replaying the tape.

## 4. Rendering and LOD

Footprint geometry is constructed in `aeris_charts_engine` (`frame/footprint_geometry.rs`) as
ordinary backend-neutral primitives. Backends preserve the resulting order, clipping, alpha, text
alignment, and pixel coordinates; no executor recalculates POC, delta, or imbalance.

Each cluster takes 90% of its bar slot at every zoom. A 5 CSS px candle body (1 device px wick) in
the bar-direction color sits on the cluster's left edge in single-column modes and at its center in
dual-column modes, with a 2 px gap to the value columns. The body width keeps the parity of the wick, so the wick sits exactly on its center line at every device-pixel ratio, and dual-column modes give both value columns the same width. At readable density each row then paints
its mode's fills, labels anchored at the candle side (left-aligned in single columns, right-aligned
in the left column of dual modes), and the POC in `poc_color`. Every number prints in the theme's
`--text-primary` (only the filled yellow POC row takes the contrast glyph). Numbers print on every cluster
or none: if the widest visible value does not fit the narrowest column, every cluster drops to cells.

Each footprint series emits its fills first, then other shapes, then text. Clusters never
overlap, so the pixels are unchanged, and batching executors draw a series in a few calls instead
of one per alternating fill and number (the WebGPU demo frame dropped from 402 to 19 draw calls).
Volume bars follow the platform order-book bar style ("Order book and footprint" in the platform
design system): a flat fill at 0.8 opacity inside a full-opacity 1 CSS px border in the same
colour and square corners. Rows keep a 1 device px gap, tighter than the order book's 2 px, so dense rows keep their bar height. Buy (ask) bars are `--positive`; sell (bid)
bars are the order-book sell colour, `#ffacbf` in light and `--negative` in dark. The cluster candle
keeps `--negative` for bearish bars in both themes. The sell (bid) side defaults to `--negative` (`#b95d6f`) and the buy (ask) side to `--positive`
(`#55b891`), the market data pair in `style_tokens.json`. The POC defaults to yellow `#e8c51a`
(`DEFAULT_POC_RGB`) in both themes; the platform palette has no yellow token, and the POC needs a hue
distinct from both sides and the warning orange. Numbers follow the theme's `--text-primary`
and retokenize on theme changes. Whole volumes below 100K print
exactly; larger and fractional volumes use compact forms (`1.5K`, `2.5M`). When the widest value does not fit the narrowest column at the 8 px floor, every number of the frame switches to the tight form: thousands abbreviate (`1.2K`, `25K`), values from 10 drop their decimals, values from 1 keep one, smaller values drop the leading zero (`.29`), and sizes below 0.01 read `<.01`. A value that still does not fit is skipped by itself; it never blanks the other numbers.

`show_bar_summary` (default true) prints a two-line summary under every cluster, centered below
its low row: `Δ` delta in the strong weight in the delta sign color, then `V` total volume in the
foreground color, at 90% of `font_size`. The summary depends only on the cluster width, never on the row height: it draws whenever
every visible bar's summary fits its cluster, so vertical compression that drops the cell numbers keeps it.
Autoscale reserves the summary height below the lowest cluster so its summary stays on screen; a
pane shorter than four summary heights omits it. Max/Min Delta stay queryable through
`footprint_bar`.

Style options restyle the same geometry and never change the stored bars or the layout. Every
default matches the description above:

| Option | Default | Effect |
| --- | --- | --- |
| `cell_color` | `null` (theme tile) | Empty boxes and placeholder cells. |
| `text_color` | `null` (`--text-primary`) | Every cell number. |
| `summary_text_color` | `null` (cell text color) | Summary `V` line. |
| `unclassified_color` | `null` (cell text color) | Volume rows whose net delta is zero. |
| `range_up_color`, `range_down_color` | `null` (`ask_color`, `bid_color`) | Candle of up and down bars. |
| `histogram_opacity` | 0.8 (204/255) | Volume-bar fill and the peak box shade, 0-1. |
| `imbalance_opacity` | 150/255 | Single-imbalance tint, 0-1; stacked runs stay opaque. |
| `text_weight` | 500 | Plain numbers and the summary `V` line, 100-900. |
| `strong_text_weight` | 700 | Imbalanced numbers and the summary `Δ` line, 100-900. |
| `font_family` | `null` (layout font) | Every footprint glyph. |
| `poc_width` | 1 | POC edge-badge thickness, 1-4: badges are 2 CSS px wider than this value (badged modes). |
| `show_poc` | true | POC fill or edge badges, and the POC marker in Summary LOD. |
| `show_imbalances` | true | Imbalance tints and strong weight; imbalance data is unaffected. |
| `show_range_strip` | true | Cluster candle; its space stays reserved. |

Out-of-range values reject the whole options update.

Autoscale keeps a stored row at most 1.6 font sizes tall, so a narrow-range bar stays a compact
column of numbers; a manually scaled axis is left alone. Numbers print at `font_size` (default 10
CSS px) while a row is at least `1.05 × font_size + 2` px tall. Every number of a frame prints at one whole-device-pixel size. Denser rows shrink the cell text
down to 8 px; rows from 7 px up to that floor print only the POC row at 8 px, and shorter rows draw cells. Automatic rows (`ticks_per_row == 0`) instead merge
stored rows in 1-2-5 steps until the configured size fits, with hysteresis: a row that falls below that minimum steps coarser at once, and a finer row is taken only once it is at least 2 CSS px over the minimum. An unchanged scale never re-buckets rows, and autoscale drift across a 1-2-5 boundary cannot flip the row size tick to tick.

LOD is selected once per frame from bar spacing and row height, so every cluster shares a layout:

- **Detailed:** bar spacing of at least 48 CSS px and legible rows (or POC-only rows of at least 7 px). The size and format shrink until the
  widest visible value fits, so a printed value is never truncated.
- **Cells:** bar spacing of at least 8 CSS px and rows of at least 2 device px: the candle and the
  mode's row fills
  and POC, without glyphs.
- **Summary:** one candle across the cluster width per bar, plus a POC marker on order-flow bars.

Frame work is bounded to the visible logical range. At the densest zoom, Summary mode is already one
candle and one POC marker per visible bar; hidden text does not enter the draw list or text atlas.
Every backend therefore receives exactly the same chosen LOD.

## 5. Storage, invalidation, and recovery

One chart-level stream owns one canonical trade tape and one derived bar vector. A footprint series
owns only visual options and a stream handle; Trade-bound ordinary bars own no provider
tape.
A bar owns sorted per-tick price levels; display grouping is applied only when presenting a bar.
There is no renderer-side cluster cache. Tip append mutates only the active bar or appends one bar,
updates its canonical scale projection, and invalidates that series. Closed bars are immutable on the
live path. Historical insertion/correction reconstructs canonical state once after the final tape is
known and replaces the affected projection once, rebuilding from the newest eligible retained tape
checkpoint. A rewritten bounded window replaces prints at or after its earliest timestamp, not
earlier sealed or raw history. Empty windows change nothing.

Vectors and the trade-ID index reuse their allocated capacity. Raw-tape retention seals complete
old bars and releases their trades while retaining their levels and session accounting. The five-session and stream-byte budgets eventually evict the oldest sealed bars and their
dependent data together. Backfill can prepend older pages until history has been evicted, after
which earlier pages are refused. Engine memory telemetry includes tape, levels, the ID index,
sealed history and retained capacities.

Device loss is irrelevant to this model: the headless tape and derived bars remain intact while the
browser executor falls back. Renderer caches are rebuilt from the same frame contract.

## 6. API surface

The Rust engine owns typed commands to create/configure a footprint series, atomically replace a
trade tape, append/correct one trade, ingest an ordered batch, query a bar and price level, and read
work/memory statistics. The WebAssembly boundary accepts typed columns for historical and live batch
ingest; object conversion is reserved for the low-frequency single-event API.

The TypeScript package exposes a dedicated `footprint_series_api` from
`chart.add_series("footprint", options)`. Its input is `footprint_trade`, not `series_data`; generic
OHLC `set_data` is rejected for this kind. `fit_viewport()` opens the footprint view (the engine's
`fit_footprint_viewport`). Queries expose bar OHLC, price levels, POC, final/Max/Min Delta, delta
percentage, bid/ask/unknown/total volume, session delta, and stacked flags. Chart-level stream methods query revision/telemetry. Data-change notifications use
`full` for replacement/historical reconstruction and `update` for a true tip update.

Options cover tick size, ticks per row, time-bar interval/anchor or trade-count/volume/range construction, imbalance
ratio/minimum/consecutive count, visual cell modes, colors, text size, summaries, and generic series
retention. Reconfiguring an order-flow presentation in place changes row size, imbalance and
display settings without replaying the tape; a different tick size or bar aggregation requires a
new stream. Visual-only options invalidate only the series frame layer.

Host callbacks receive derived snapshots only through ordinary chart query/event paths. Aeris Terminal
and other hosts remain authoritative for feed subscription, exchange calendars, and choosing
session IDs; none of those concerns enter the renderer.

## 7. Verification and performance evidence

### Reference fixture and release baseline

The dense order-flow reference view is deterministic: 20 one-minute bars, 11 price levels per
bar, a 0.25 tick size, and paired buy/sell prints at every level. It is used by the GPUI
`plan_bench` fixture at 1600×900 CSS pixels, DPR 1.5, and 72 px bar spacing, where detailed LOD
must emit the cell text runs. The WebGPU `perf_gate` Target J consumes the same frame contract
with a resolved atlas quad for every text primitive and guards a 2 ms p99 CPU-side encoding
budget; this measures scheduling and upload preparation, not device present time.

The sustained native release baseline remains Target D: 2,500 retained one-minute bars with 100
trades per bar, a 100-bar live batch, and a 10-bar correction batch. Its budgets are 300 ms for
historical load, 50 ms for the live batch, 300 ms for correction, and 16.67 ms for frame
construction, with retention bounded to the configured history. Commands and thresholds are kept
in the release examples so a clean `--release` run can be compared without importing machine-
specific timings into the repository.

The finite GPUI real-window probe was also exercised on the current Windows display with the
footprint fixture: 30 frames at DPR 1.25 and 500 source bars produced 24 cached text runs (zero
misses), with adapter p50/p99 of 2.005/4.508 ms and GPUI paint p50/p95/p99 of 2.005/2.369/4.341 ms.
These numbers are an observed host run, not a portable release budget; the probe does not expose
native WebGPU device-present timing.

The 2026-09-26 release gate measured the same dense fixture through the native WebGPU CPU-side
encoding path: 120 resolved text primitives produced 120 atlas instances, with a 0.00 ms p99
encoding sample against the 2.00 ms Target J budget. The Chromium footprint suite also passed all
six cases, including the WebGPU shared-frame path. These checks cover executor scheduling and
browser integration; native device-present timing and the GPUI display-specific numbers above
remain diagnostic rather than portable budgets.

Order-flow milestone evidence was captured on 2026-09-26. The GPUI pane capture used
`AERIS_CHARTS_GPUI_FEATURE=footprint` at DPR 1.25 and produced a 1543×873 image for the dense
12-bar fixture; the image was visually inspected for readable cell text, stable column alignment,
and unclipped pane content. The browser accessibility review passed the focused
`unified_interaction_accessibility.spec.mjs` contract: one bounded application surface, hidden
canvas pixels, a silent live region during streaming, and keyboard drawing edits that roll back.
The capture image remains a transient milestone artifact; the command and metadata are recorded
here so the evidence can be reproduced without adding binary fixtures to the repository.

Deterministic synthetic tapes cover grid boundaries, unknown-side handling, quote/tick-rule
classification, equal timestamps and sequences, late events, corrections, session resets, all bar
modes, bid/ask/total/delta levels, POC ties, mean-reverting Max/Min Delta paths, both imbalance sides,
and stacked-run breaks. Frame tests cover every shipped LOD and primitive ordering. Browser tests
exercise the same engine-built frame through Canvas2D and WebGPU as well as typed ingest and public
queries; GPUI and native consume those existing backend-neutral primitive kinds without footprint
math or footprint-specific executor branches.

The release evidence fixture measures a large historical tape plus sustained live append. It records
aggregation/rebuild work, frame CPU, draw count, upload bytes, retained memory, and allocations.
Acceptance requires tip updates not to rebuild prior bars, stable memory under configured retention,
and bounded visible-frame work as history grows.
