# Depth, liquidity, and tape views

## Ownership

A depth stream is a bounded chart-side projection of a host publication. The host owns provider
sessions, market-by-order assembly, recovery, and the authoritative market book. Aeris Charts owns
only the validated state needed to render and query one chart consistently. Reusing a host key
returns the existing stream only when its options match; dependents hold the stream identity and do
not copy the book.

The same rule applies to time and sales: it is a newest-first filtered view of the existing shared
classified trade tape. It does not retain a second trade list or classify events again at query
time.

## Book contract

A full snapshot supplies a signed microsecond timestamp, exact `u64` sequence, bid and ask levels,
and optional order counts. Prices must be finite and exactly aligned to `tick_size`; sizes and
counts are validated together; duplicate levels and crossed or locked snapshots are rejected
atomically. Incremental rows additionally carry their previous sequence. A mismatch returns a
typed `DepthResyncRequest`, marks the stream stale, and rejects every later delta until a valid new
snapshot replaces the state. The engine never fills a missing sequence.

Each side, batch, history bucket ring, total retained history cells, event list, replay tape,
checkpoint set, heatmap count, event layer, and depth profile has an explicit cap. History rolls at the configured
microsecond interval and evicts the oldest buckets until both the bucket and cell ceilings hold.
Memory telemetry includes current levels, history vectors, event labels, replay state, checkpoint
snapshots, and retained heatmap pixels.

Queries read one canonical view:

- best bid/ask and size at an exact price;
- cumulative depth and imbalance over N levels;
- a touch-centered ladder with minimum-size and maximum-distance filters;
- filtered cumulative bid/ask curves derived from the ladder;
- newest-first time and sales with minimum-volume, side, and row-count filters.

## Rendering

The heatmap maps the configured fixed price extent into RGBA rows. Minimum and maximum size define
the intensity scale before upload; bid/ask colors and opacity remain engine options. Finalized
history is packed into absolute 32-bucket chunks with stable image keys. Only the incomplete edge
chunk changes when a bucket closes, and every live update replaces one one-pixel-wide image. A
512-bucket view therefore emits at most 17 finalized images plus its live edge instead of one draw
per cell or bucket. Ordinary series paint after the underlay, so host trade series overlay the
liquidity image without a renderer-specific path.

A depth profile ("DOM on chart") draws the current book as bars anchored at a pane's right edge:
one bar per row of whole ticks within `levels_per_side` levels of the touch, spanning those ticks on
the right price scale, with its length proportional to the row's size against the largest drawn row.
A row is one tick while a tick is tall enough to print a size; when the chart is zoomed out further,
rows merge the smallest 1-2-5 multiple of ticks that restores that height and sum each side's sizes,
so the book stays readable at any zoom and rows start on round prices. A merged row at the touch that
holds both sides splits its height, asks above bids. It
reads the canonical (or replay-projected) book at frame time, so it keeps no copy of the levels and
every depth mutation reaches it through the same scene invalidation as the heatmap. Bars paint in
pane chrome above series and below price lines in the platform order-book style: bid bars in the
painted theme's `--positive` and ask bars in `--order-book-negative` (`#ffacbf` in light,
`--negative` in dark), each a flat fill at opacity 0.8 inside a full-opacity `--border-width`
border with square corners. Each side fades to transparent over its last 28%, away from the spread
(asks toward the top, bids toward the bottom). `opacity` (default 1) multiplies the whole layer,
and a level's size prints inside its bar in `--text-primary` only when the row fits
the text.
`set_depth_profile_options` restyles a profile in place (levels, width, colors, opacity, sizes)
under the same validation as `add_depth_profile`. Profiles are capped per chart and removed with
their stream.

Microstructure markers are host facts. Iceberg refill, pulled liquidity, size cluster, and sweep
events carry time, price, size, optional side, and a label capped at 256 bytes. Charts validates,
retains, replay-masks, LOD-collapses, and renders them through an explicitly pane-bound event layer;
it does not detect them. DOM ladder and time-and-sales list panels remain host UI.

All executors consume the same `Prim::Image` and marker primitives. Canvas2D, WebGPU, native, and
GPUI do not reconstruct book state, color scaling, LOD, or replay semantics.

## Browser boundary

Snapshots and updates cross WASM as parallel typed arrays. Timestamps must be exact JavaScript-safe
integer microseconds. Provider sequences use high/low `Uint32Array` words so the boundary never
rounds a `u64`; returned sequences and trade IDs are decimal strings. Optional order-count arrays
use `0xffffffff` for unavailable values. Event numeric fields remain columnar, with an optional
aligned JSON label vector because JavaScript has no typed string array.

## Replay and recovery

The host replay clock never deletes future source truth. Depth queries switch to a projection built
from the newest eligible snapshot/checkpoint and apply only events at or before the clock. A seek
backward restores the nearest checkpoint, recorded every 1,024 events and capped at 64, then reports
the suffix work. Heatmap finalized buckets and the active edge use the same cutoff; event layers omit
future markers. Clearing the clock immediately returns every query and frame to the canonical live
view.

## Verification evidence

Deterministic engine fixtures cover snapshot validation, negative and fixed-grid prices, optional
counts, atomic batches, gaps and resync fencing, bounded history, ladder/study filters, event caps
and LOD, backward checkpoint seeks, future ingest during replay, stable heatmap chunk keys, and
live-edge replacement. Browser fixtures cover Canvas2D and WebGPU typed ingest, gap recovery,
replay masking, heatmap/marker rendering, exact sequence strings, and classified time-and-sales.

The 2026-09-27 release `perf_gate` Target L ran two 1.2-million-update passes. Its worst 100,000-row
batch was 10.05 ms, heatmap frame construction was 0.34 ms, the dense 512-bucket view used 17 image
primitives, live-edge upload was 512 bytes, and retained depth memory stayed flat at 66.03 MiB. The
GPUI scene-construction gate rendered the same dense 512-bucket/128-row heatmap as 17 image runs at
0.053 ms p99 against the shared 2 ms budget. These are observed measurements on the milestone
machine, not claims about device-present time.

The WebGPU focused fixture produced and inspected a transient chart screenshot with the heatmap and
host marker visible. The accessibility review uses the existing unified chart contract: one bounded
application surface, canvas pixels hidden from the accessibility tree, silent streaming updates,
and keyboard interaction owned by the host surface. Depth adds no focusable DOM, announcements, or
parallel interaction model. Binary screenshots remain transient; their deterministic setup is kept
in `examples/web_demo/tests/depth.spec.mjs`.
