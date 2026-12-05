# Aeris Charts Architecture

## Purpose

Aeris Charts is a high-performance financial chart engine. It provides chart state, interaction behavior, drawing tools, indicators, frame construction, and multiple rendering backends for [Aeris Terminal](https://aeristerminal.com) and browser hosts.

The engine is backend-neutral and host-neutral. One canonical state must produce equivalent frames across GPUI, WebGPU, Canvas2D, and native test rendering. Performance, visual parity, deterministic behavior, and bounded resource use are product requirements.

Source code, tests, and measured release behavior are the implementation truth. This file must change in the same commit whenever the architecture changes.

## Trading held-order boundary

The engine's `Inactive` order status represents a held, non-executable group leg. Its muted token, dashed line, and explicit label distinguish it from a working order in the shared frame across backends. The control cluster omits the cancel cell, and pointer and keyboard input emit neither modify nor cancel intents by default. A host may explicitly opt into those actions through `set_inactive_order_actions_enabled`; switching policy clears any in-progress drag. Broker activation remains host-owned and arrives through the next order snapshot.

## Data flow

```text
Host API and market data
    -> aeris_charts_core validation, data, scales, and options
    -> aeris_charts_engine chart state and interaction
    -> ChartFrame and aeris_charts_render DrawList
    -> GPUI | WebGPU | Canvas2D | tiny-skia executor
    -> pixels and frame metrics
```

Browser hosts enter through `packages/charts`, which translates the supported public TypeScript API into typed arrays and WebAssembly calls. Rust hosts use the `aeris_charts_engine` crate directly and select a renderer crate. Every Rust crate is repository-only (`publish = false`): hosts such as Aeris Terminal consume them through pinned Git revisions or local paths, and nothing is published to crates.io. The workspace builds as Rust edition 2024 with the toolchain pinned in `rust-toolchain.toml`; its `rust-version` is the minimum Rust a consuming host must use. The GPUI executor tracks a reviewed Zed commit. Rendering backends consume prepared frame data; they do not own chart semantics.

The published package builds the complete WASM graph with Cargo release optimization level `z`,
then runs wasm-opt `-Oz`. Native release builds retain optimization level 3. Benchmark provenance
records the applicable Rust optimization level so size-oriented WASM results are not compared as
if they came from the native throughput profile.

The web demo exposes the curated terminal indicator suite in a categorized, searchable Indicators catalog (Moving Averages, Trend & Cloud, Volatility & Channels, Momentum & Oscillators, Volume & VWAP, Sessions & Levels) alongside interactive Sessions / Killzones controls supporting any IANA time zone and editable `HH:MM` ranges. Entries create their engine bindings on demand and remove all owned outputs and synthetic volume dependencies when cleared. RSI uses the same engine calculation and oscillator pane as package consumers; no separate demo formula is maintained.

Canonical series data uses opaque chart-local `u32` identities mapped to reusable storage slots. Identities are never reused, removed identities are classified as stale, and slot-backed vectors remain bounded by peak concurrent series rather than lifetime add/remove count. Each ordinary series owns one timestamp column and either one scalar value column or four OHLC columns. `PlotList` owns only a dense range or sparse logical-index mapping plus its chunked autoscale cache; allocation-free views join that mapping to the canonical values for queries and frame construction. Dense aligned mappings carry no per-row index allocation. Indicator outputs own one scalar value column and alias a contiguous source-time range by identity, so they duplicate neither source timestamps nor plot values. The merged timestamp union remains independently owned because ordinary source series are independently mutable and may diverge or carry whitespace. It carries a generation that changes only when its contents change; axis synchronization reads merged times in place on the canonical time axis, materializing tick times only for a sequence axis or for a changing time projection. An unchanged projection without a sequence axis skips tick and synced-endpoint work. Time weights use the union generation and projection revisions, while value-only current-bar updates retain the O(1) fast path; both the source mutation and indicator propagation synchronize the axis so output-driven base-index moves remain visible.

Each canonical built-in series also owns an eager fanout-16 row-summary pyramid. A summary stores only six `u32` source-row identities: chronological endpoints, OHLC low/high, and close minimum/maximum. Values are always dereferenced from the canonical columns, so the hierarchy adds no second value owner and preserves whitespace. Point and tail mutations repair one node per affected level; typed batches repair the affected range once; historical insertion, replacement, and retention rebuild or repair the exact affected hierarchy before the mutation is visible. The same endpoint summaries bound latest and predecessor lookup to at most fanout work per hierarchy level even across pathological whitespace; no parallel predecessor index or value history is retained. Series removal releases the hierarchy with the canonical storage slot. Custom-series host geometry is not summarized because its semantics are not engine-owned.

Each canonical series also carries a data generation. An ascending typed batch is sanitized once at the host boundary, merged into its source in one data-layer operation, then synchronizes merged time points, tick weights, dependent indicators, and frame generations once. Pure tail batches append weights incrementally and re-derive the first tick's inferred weight from the first/last times and point count in constant time; if a retention cap trims the front during a batch, the changed first time forces a weight rebuild instead. The first mark lives outside weight buckets, so reclassification never shifts a history-sized bucket. Historical batches merge in `O(n + k)` and reindex once rather than once per input row. A data-layer transaction that actually rebuilds the timestamp union temporarily captures its prior union and emits one old-to-final logical mapping through common timestamps when the engine synchronizes. Current-bar replacements and pure tail appends capture and map nothing, and no second merged timeline survives the synchronization boundary.

One core validator defines canonical numeric time: a finite, integral count of whole UTC seconds in
the inclusive range `-62167219200..253402300799` (years 0000..9999). Hosts do not auto-convert
numeric timestamps. Out-of-range errors include a likely milliseconds, microseconds, or nanoseconds
hint when dividing by that unit would enter the supported range. Direct set/update batches validate
all timestamps before repair or mutation and reject atomically; single updates likewise preserve
state. Shared-ring drains may reject individual rows because producer drains cannot be rolled back.

## Crate boundaries

### `aeris_charts_core`

Platform-free chart fundamentals: validated canonical columnar data, compact plot index/view storage, ranges, options, formatting, price scales, time scales, tick marks, and shared math. It also exposes structure-level payload and capacity attribution for memory evidence; these counters are not allocator, WASM-page, or browser-memory measurements. Media-space calculations remain `f64`; conversion to backend coordinate formats happens at rendering boundaries.

`TimeScaleCore` keeps the exact right offset for gestures, kinetic and animated scrolls, and the public scroll position, but converts coordinates through a painted offset: the exact offset's distance from the `snap_origin` offset, rounded to whole horizontal device pixels at the current bar spacing. `snap_origin` restarts at the current offset whenever the bar spacing changes, and a zoom restarts it after re-anchoring, so the point under the cursor stays exactly in place across zoom steps. The engine pushes the frame's horizontal pixel ratio into the time scale during layout and at every frame build. A pan at constant spacing therefore translates every painted position, hit test, and sub-pixel conflation bucket by the same integer number of device pixels, so per-bar rounding, histogram gap alignment, density buckets, and line antialiasing never reshuffle while the chart moves; a pan advances in one-device-pixel steps.

General Cartesian scale foundations live beside, rather than inside, the financial scales. `LinearScale`,
`LogScale`, and `SymLogScale` map continuous numeric domains and emit bounded deterministic ticks;
`BandScale` and `PointScale` map caller-owned category indices without retaining labels or allocating
category state. All five keep their math in `f64`, accept reversed ranges, and have no host or renderer
dependency. Linear normalization, interpolation, and tick selection remain finite for every pair of
distinct finite domain endpoints, including spans whose direct subtraction overflows. General axes with
explicit numeric, temporal, band, or point domains use these scales during
shared layout and axis-frame construction; temporal coordinates reuse the linear transform over validated
JavaScript-safe epoch milliseconds while the engine owns UTC calendar interval selection and formatting.
`PolarPlot` is the host-neutral `f64` media-space transform for the G6 polar families: it resolves a
center and bounded outer radius from a plot rectangle, maps clockwise angles from twelve o'clock,
and inverts pointer coordinates using the same convention. `AngularCategoryScale` defines bounded,
equal category sectors and resolves pointer angles against the same clockwise or reversed order.
`PolarSector` validates one bounded annular sweep and visits its media-space triangle mesh without
allocating, using the same radial and angular bounds for exact pointer hits. Each sector emits at
most 1,024 triangles; visible arc subdivision targets a quarter media pixel until that cap applies.
`PolarPolygon` visits one center-fan triangle per category from caller-owned normalized
radii. At rest it checks the one angularly indexed fan triangle in unit coordinates and uses
constant work for a hit. Ordered sampled rays use a binary search and the same ray-edge boundary
as the emitted fan; unordered moving rays check the emitted triangles. It retains no point copy.
The engine retains a bounded
per-series category projection and radar radii keyed by scene generation, so pointer queries do
not rebuild the category mapping or scan the values. Polar area and radial bar use that projection
to test at most three neighboring sector candidates. Pie retains ordered slice boundaries and
binary-searches the pointer angle. Each cache holds at most 64 series, evicts deterministically,
and contributes to engine memory accounting; data, axis, layout and option changes advance scene
generation. The release performance gate measures 4,096-category exact hits and cache capacity.
Polar axes with effective explicit or automatic domains now emit bounded angular spokes, radial rings, and
collision-filtered labels through the existing ordered underlay and `AxisFrame`. Explicit polar
ticks may override generated labels. Browser Canvas2D/WebGPU pixel fixtures and a 1.25× GPUI/native
window capture cover polar fills; other scale and platform captures retain their separate gates.
The public `pie` series binds a category/value dataset to a polar pane's angular and radial axes;
a positive inner radius makes it a donut without a separate series kind. `GeneralPolarOptions`
defines its sweep, inner/outer radius, and angular padding. Pie and radial-bar angles use the
pinned Recharts 3.10.1 polar convention (radians, zero at three o'clock, positive
counter-clockwise; `PolarUtils.polarToCartesian`), converted to the `PolarPlot` convention only
when building a `PolarSector`. Defaults match Recharts `Pie`/`RadialBarChart`: a `0..2π` sweep
and an outer radius of 80% of the polar radius; an end below the start sweeps clockwise. The
browser boundary fills omitted polar fields from the series kind's defaults. Pie
valid positive rows normalize by their maximum before summing, so finite input cannot overflow the
total. Zero and missing rows do not emit slices. The engine uses `PolarSector` for both exact hits
and shared-frame `MeshFill` lowering. One ordered mesh groups each sector's triangles so
Canvas2D and native apply translucent alpha once across their union, while WebGPU receives one
ordered triangle run and GPUI receives one mesh paint operation with coverage only on exposed
edges. Sector data labels use bounded shared-frame leaders from the outer edge to collision-filtered
text within the plot; every executor receives the same ordered line and text primitives.
Radar binds category/value rows to the same angular and radial axes. Automatic
angular domains union bound category labels in insertion order; automatic radial domains include
zero and valid radar values. A bounded per-series polygon projects category values through the
effective radial view, treats missing categories or values as zero-radius vertices, and shares
that fan geometry between frame fill and exact hits. The frame emits a single `MeshFill` and closed outline and
optional row markers through the existing primitive and point pool contract. Radar transitions
sample fixed spokes or a bounded union of source and target spokes as described below.
Polar area and radial bar use the same category order, radial view, sector tessellation, and
exact-hit visitor. Polar area keeps sectors on the angular axis spokes (twelve o'clock,
clockwise) and maps value to annular area by interpolating squared radii before taking the square
root; its sweep scales and offsets that spoke layout. Radial bars follow Recharts
`RadialBar` in `layout="radial"`: each category owns one concentric ring of the inner..outer band
in category order from the inside out, inset by the default 10% `barCategoryGap`, and its value
sweeps the ring from the Recharts `getBaseValueOfBar` baseline along the configured angles in
proportion to the radius-axis domain. They have no background track and ignore angular padding.
An at-rest radial-bar hit resolves the ring from the pointer radius and tests one sector. Zero or
missing values emit no sector. Reverse angular axes reverse sector or ring order. The engine owns selection and
keyboard navigation for all four families, and the shared transition clock drives their sectors.
The financial coordinate path does not dispatch through them.
G7 reserves an axis-free `HorizontalDomain::Layout` pane for hierarchy and flow families. It
uses the existing pane lifecycle, bounded horizontal-domain registry, V2 persistence, and shared
frame without adding general data capacity to financial-only charts. The engine's lazy
`GeneralLayoutStore` owns typed funnel stages, flat parent-linked hierarchy nodes, and flow
nodes/links, separate from XY columns. Validation atomically rejects duplicate or absent IDs,
nonfinite/negative weights, orphaned or cyclic trees, and cyclic flows. Trees require one root,
leaf weights, derived internal weights, and at most 32 levels; flows cap directed path depth at 32.
The store caps rows, links, text, per-dataset capacity and aggregate retained capacity, releases
its allocation when empty, and uses monotonic dataset handles so removal cannot retarget a stale
handle. Series admission reserves worst-case geometry cache capacity within the aggregate store
limit; data replacement rechecks that reservation before invalidating bound caches. Engine input now resolves exact layout hover after pane primitives and general marks,
selects a layout item on primary click, clears selection on Escape, and clears stale hits
when source data or series are replaced or removed. Focused layout-item Enter/Space
selection also routes through the input controller. The browser accessibility controller
discovers layout series through stable chart handles, pages their semantic snapshots for
keyboard navigation and live announcements, and forwards selection keys to that controller.
Replacing a shared layout dataset notifies every bound browser series handle, so subscribers
refresh their semantic view together. Restored handles remain stable until removal or disposal.
The engine-drawn general tooltip and the browser DOM general tooltip describe layout hover as a
single semantic item; layout panes have no shared horizontal tooltip domain.
The keyboard-focused layout item gets one engine-owned circle stroke in the ordered frame,
positioned from cached mark geometry (or an internal hierarchy node's cached region) and
cleared when its dataset or series disappears.
The browser controller applies focus color and size to that marker.
Canvas2D/WebGPU interior pixel fixtures cover the four layout fills, and a GPUI/Canvas2D
structural fixture covers their shared frame marks and focused marker at DPR 1, 1.5 and 2.
The GPUI general gallery and the browser general dashboard render one shared catalog,
`examples/web_demo/general_catalog.json`, written in the public browser API shape (axes, series
options, object rows, layout inputs and references). The dashboard passes each entry straight to
`create_chart`, `add_axis`, `add_series`, `add_layout_series` and `add_general_reference`; the
gallery translates the same entry into engine calls with the browser defaults and rejects any field
it does not translate, so both hosts show identical examples covering every series kind and its
modes (interpolation, line styles, symbols, gradients, rounded bars, grouping and stack modes,
log/symlog/temporal/reversed, hidden-line and three-axis layouts, engine-binned histograms,
references, polar sweeps and layout families). Pointer
samples use the standard GPUI input adapter. Cards carry only the chart, with the engine-drawn
legend enabled; browser cards mount as they approach the viewport and stay mounted until the
dashboard deactivates or a filter hides them.
A funnel series uses
the same ordered `MeshFill` stream as other general geometry: each stage's trapezoid tapers from
its value to the next stage, with the final stage tapering to zero. A cached dataset maximum
normalizes width without summing potentially huge finite values; exact hits compute the row from
the pointer's vertical position in constant work, then test the same interpolated trapezoid edge.
Hierarchy and flow defaults follow pinned Recharts 3.10.1 `Treemap`, `Sankey` and
`SunburstChart`. Treemap series derive normalized leaf weights and run Recharts `squarify`
(golden-ratio worst score, data-order rows along the short side, whole-pixel rounding with the
remainder on each row's last cell, a flush final row, no inset or gap) over the plot rectangle.
A per-series cache keyed by the plot rectangle keeps frame construction, exact leaf hits and
focus positions on identical `f64` geometry and is cleared atomically when the hierarchy changes.
Zero-weight leaves emit no mark. The frame paints every leaf in the series' flat fill with no
backdrop: the shared `frame::seamed_cell_rect` insets each cell so a 1 CSS px seam shows the chart
background between neighbours, as the heatmap grid and calendar heatmap cells do, plus Recharts'
14 px left-aligned name where it fits. A leaf's signed `color_value` remains an opt-in that shades it
between fixed neutral, up and down colors by magnitude.
Sankey series run Recharts `computeData` with its defaults: a 5 CSS px margin, 10 px nodes and
padding, longest-path columns with sinks justified to the last column, a shared value-to-pixel
ratio from normalized finite link values, 32 relaxation passes with collision resolution, link
offsets ordered by the far node's position, and the skipped-column obstacle pass. Links are the
Recharts cubic path with `linkCurvature` 0.5, stroked as wide as their value; the engine
flattens each into at most 24 segments offset along the curve normal, and the frame mesh and
exact link hits test those same triangles, so every executor inherits the curve through
`MeshFill`. Nodes use Recharts' own `#0088fe` fill at 0.8 opacity, links the series color at
0.2 opacity, and nodes paint over links. The per-series plot-keyed cache holds the node
rectangles, node columns and link curves; a dataset replacement clears it.
Sunburst series use the same hierarchy weights and sibling order as treemap. Like Recharts, the
root is a 50 CSS px center hole (capped at half the radius on very small plots), the root counts
as one ring level so rings stop one ring short of the outer radius, rings are 2 px apart, the
first child starts at three o'clock and runs counterclockwise, every sector uses the flat series
fill with a 2 px white outline, and each sector shows its own data value in 12 px text where it
fits (`data_labels` switches the text to node names). Each cached `f64` sector is tessellated
into bounded shared-frame triangles, and its hit test checks those same triangles, so the hole
and ring gaps never hit; zero-weight subtrees emit no sectors. Plot changes rebuild the cache,
and data replacement clears it alongside the treemap and Sankey caches.
G9 adds Gantt, calendar heatmap and Marimekko layout inputs to the same store, validation,
persistence, hit, tooltip and accessibility paths, in the standard build. Defaults follow pinned
Apache ECharts 6.1.0. `general_layout/gantt.rs` validates unique task IDs, bounded UTC
epoch-millisecond times with `end >= start`, progress in `[0, 1]`, contiguous groups, and
acyclic finish-to-start dependencies (at most 32 per task and the flow-link cap in total). The
optional current-time line is host data: the engine never reads a clock, so frames stay
deterministic. Rows have a fixed pitch with one header row per group, and each Gantt series owns
a clamped first-row viewport. Frame construction, exact hits and focus anchors resolve only the
visible rows, so work is bounded by the pane height rather than the task count; dependency arrows
whose endpoints are off screen are not drawn, and a scroll thumb shows the position. The input
controller routes a wheel over a Gantt series to that viewport before any time-scale policy and
consumes it only when the viewport moves, so at either end the wheel follows the normal policy;
keyboard accessibility focus reveals the focused task through the same engine operation. The
viewport is view state, not V2 state. Time ticks reuse the general temporal-axis tick selection.
`general_layout/calendar.rs` maps each day by an explicit UTC policy,
`floor(epoch_ms / 86_400_000)`, independent of the chart's display time zone. A calendar covers
whole UTC years (at most ten); its accessibility items are every day offset from the first
covered January 1, with `NaN` semantic values for days without data, so keyboard navigation moves
by exactly one day or week across gaps. Its snapshot carries `grid_stride: 7`; the browser
controller then maps Left/Right to one week and Up/Down to one day instead of switching series.
Day cells snap to whole pixels with the shared 1 CSS px background seam and no cell frame, empty
days paint a neutral tile in the grid color and have no hit, and month boundaries are 2 CSS px
seams in the chart background; they, localized month names, host-supplied weekday labels and a
continuous color legend are ordered-frame marks. `general_layout/mosaic.rs` sizes Marimekko columns by column total and
segments by share, in first-appearance order, and paints an in-canvas legend with one entry per
segment because the series-level legend toggles whole series, not segments. These three families
have no value transitions; updates apply immediately.
G12 adds nine relationship and hierarchy layout families that ship only in the complete build:
gauge, chord, tree, dendrogram, circle packing, icicle, network, Venn and word cloud. Their
modules (`general_layout/gauge.rs`, `graph.rs`, `chord.rs`, `tree.rs`, `packing.rs`, `icicle.rs`,
`network.rs`, `venn.rs`, `word_cloud.rs`) compile only with the `complete` feature. The kinds
and the `Gauge`, `Graph`, `Sets` and `Words` layout inputs are unconditional enum variants.
`GeneralLayoutSeriesKind::requires_complete_build()` gates creation in
`add_general_layout_series`, which V2 restore also passes through, and the standard build rejects
those inputs at dataset validation. Both fail with `complete_build_required` before any state
changes. Everything only those families consume also compiles only with `complete`: the
`hierarchy_orientation`, `collapsed`, network and word cloud fields of
`GeneralLayoutSeriesOptions` and of the V2 layout series record, their option types, the
collapse toggles in the input controller, the accessibility `expanded` and `placed` item fields,
and the matching WASM option parsing. The standard build keeps the four input variants but skips
their serde field code, so persisted data deserializes as an empty placeholder that validation
rejects. Its V2 restore ignores the option keys, so state carrying only their defaults on shared
families restores, while the package and WASM boundary reject the options with
`complete_build_required`. `general_layout/graph.rs` is the shared graph input of chord and network: nodes
`{ id, label, category?, value?, x?, y? }` and directed edges `{ source, target, value = 1 }`.
Cycles and self-links are allowed, a repeated `(source, target)` pair is rejected, and the store
caps graphs at 4,096 nodes and 16,384 edges. Nodes sharing a category share a color slot.
Gauge follows the pinned ECharts 6.1.0 `gauge` defaults: a 75% radius, a 270° clockwise track from
225° to -45°, at most 32 ascending value bands, an optional progress arc, ten split lines with five
ticks each, a kite pointer, and title and value text. Values clamp to the track ends. Value
updates use the shared layout transition, which paints the presentation value while the text
reports the committed value. Chord follows the ECharts chord layout with d3-chord ribbon
semantics: groups span the larger of a node's explicit value and its edge flow, and edges claim
subgroups in input order. The 3° pad follows only nonempty groups and is capped at half the
circle; ECharts also pads empty groups. Tree (d3-hierarchy `tree()`, Buchheim), dendrogram
(`cluster()`), circle packing (`pack()` with the seeded d3 LCG shuffle) and icicle
(`partition()`) reuse the hierarchy input. The `hierarchy_orientation` option (`horizontal`,
`vertical`, `radial`) is validated per family: trees and dendrograms accept all three, icicles
the first two, and other families only the default. Tree and dendrogram collapse state is a
persisted list of node IDs with children. Only the engine input controller toggles it, on a
primary click or on Enter/Space while a layout datum has keyboard focus. A collapsed node lays
out as a leaf, its descendants leave hits and accessibility, and accessibility items carry
`expanded`. New data drops IDs that no longer name a node with children.
Network lays out a graph by `network_layout`. `force` follows d3-force 3.0: phyllotaxis start,
seeded jiggle, `forceLink`, Barnes–Hut `forceManyBody`, `forceCenter`, velocity decay 0.4 and an
alpha schedule that settles in 300 ticks. `circular` places nodes on a circle in input order, and
`fixed` uses each node's `x`/`y`. The simulation steps at a fixed 60 Hz tick on the host clock and
takes at most two ticks per clock call. Two clock sources share one timebase,
`set_general_animation_time_ms` and `input_tick`, so `general_transition_active` and
`input_animating` both report a running simulation and either host loop can drive it. Measured in
release builds at the caps, one tick costs a median 2.553 ms and a 95th percentile 2.827 ms. Under
reduced motion every simulation settles synchronously instead of animating (about 0.8 s at the
caps) and never requests frames. The input controller owns the network gestures inside the shared
press arbitration. A press on a node becomes a drag past the 5 px threshold: the node follows the
pointer with d3's drag alpha target and pins where it is released (`pinned`). Escape or capture
loss restores its prior pin and position. A press on empty network space pans `network_view`, and
the wheel and pinch zoom that view around the pointer (0.1 to 10) before any time-scale policy.
An unmoved press is an ordinary layout click. V2 stores `network_layout`,
`network_link_distance`, `pinned`, `network_view`, and the settled force `positions`. An export
during a running simulation keeps the previously persisted positions, and a restore with
positions installs them settled without simulating. The engine enables serde_json's
`float_roundtrip` feature so persisted `f64` values survive export, import and export bit-exactly.
Venn takes exclusive venn.js-shaped regions (at most 8 sets and 255 regions). Two and three sets
are area-proportional (bisection on the lens area, then a bounded Nelder–Mead fit for three);
larger diagrams are a labelled ring approximation whose overlaps carry no area meaning. Word cloud
places at most 500 words by descending weight on a deterministic spiral. Engine-measured text
boxes collide through a bounded spatial grid, and every second word may rotate 90°. Words that
find no spot are omitted and reported through the accessibility `placed` state.
`invalidate_text_measurements` drops the placement cache so a loaded font re-places every word.
venn.js 0.2 and d3-cloud 1.2 are named algorithm references; no implementation code was copied.
Frame construction, exact hits and focus anchors of each G12 family read the same per-series
geometry: plot-keyed caches for chord, hierarchy, Venn and word cloud, and the simulated
positions through one view transform for network.
G13 adds three map layout families that ship only in the complete build: choropleth, bubble map
and flow map, over the `Geo`, `GeoPoints` and `GeoLinks` layout inputs. The kinds and inputs are
unconditional enum variants gated like G12's; `general_layout/geo/mod.rs` holds the input types in
both builds, and its `decode`, `projection`, `earcut`, `choropleth`, `marks` and `view` modules
and the `map_view` series option compile only with `complete`. Hosts supply GeoJSON or TopoJSON;
Aeris bundles no world geometry. `decode.rs` streams coordinates from the JSON tokens straight
into flat position and offset buffers (no intermediate JSON tree), follows topojson-client 3
`feature()` for TopoJSON arcs, stores rings open, and stops at 4,096 features, 262,144 positions,
65,536 rings and 2^20 arc references while it fills them. The WASM boundary recognizes map data
by a skim of its `type` tag so a topology decodes in one pass. V2 state stores a map dataset as a
canonical GeoJSON FeatureCollection that decodes back bit for bit. `projection.rs` is ported
from d3-geo 3.1.1 (ISC, notice retained in the file): Mercator, Equal Earth, Natural Earth,
orthographic, conic equal-area and identity raw projections, rotation, antimeridian cutting,
hemisphere clipping, adaptive resampling, the Mercator clip extent and `fitExtent`, with stream
semantics that keep projected rings, bounds and fitted scales within floating-point rounding of
d3. `earcut.rs` is ported from earcut 3.2.4 (ISC, notice retained) with a step budget that bounds
degenerate input. A choropleth series owns one cache per plot rectangle: the fitted projection,
projected rings, the triangle mesh, a uniform hit grid of at most 64×64 cells (features covering
more than 16 cells are tested on every hit), one interior anchor per feature, and the map
rectangle above the legend. Its reservation is admitted against the layout store budget at
series creation. Colors are not cached, so value, theme and scale changes repaint without
reprojecting. Fills, borders, line and point features, labels and the sequential, diverging or
quantized legend lower to the shared `MeshFill`, polyline, point and text primitives, so every
executor inherits them. Hits test the same projected rings even-odd.
A pane's first choropleth series is its base map. Bubble and flow caches key on the plot and on
the base cache's build stamp, so a base rebuild (new data, resize, another base) rebuilds them
against the new projection; without a base map they fit their own projection to their marks.
Feature anchors resolve to the d3 `geoCentroid`. Flows stream each link as a two-point
LineString through the d3 pipeline, resampled at the precision the deepest zoom needs and capped
per link, so a zoom never reprojects. `view.rs` owns the persisted `MapView` shared by every map
series of a pane: caches hold pre-view coordinates, and a view change maps them through one
affine transform and clips triangles and polylines to the map rectangle. Zoom is 1 to 32 and pan
stays inside the fitted map. The input controller owns map gestures inside the shared press
arbitration: a press inside a map becomes `MapPan` past the drag threshold, capture loss or
Escape restores the prior view, an unmoved press is a layout click, and the wheel and pinch zoom
around the pointer after network views and before any time-scale policy. Frame construction,
exact hits, tooltips, accessibility items and focus anchors of the three families read the same
caches through the same transform. Map value updates apply immediately without transitions.
G14 adds four 3D layout families that ship only in the complete build: bar, scatter, line and
surface, over the `Points3d` and `Surface` layout inputs, gated like G13's. `general_layout/chart3d`
holds the input types in both builds; its `camera` and `scene` modules and the `camera_3d`
series option compile only with `complete`. Every 3D series of a pane shares one ECharts GL
`grid3D`-shaped 100-unit axis box and one camera owned by the pane's first 3D series. One scene
cache per pane, held by that owner and admitted against the layout store budget, stores the
projected, back-face culled, Lambert-shaded and depth-sorted triangles of every visible 3D series
as one per-triangle-colored mesh, each triangle's owner for picking, and the projected box
(back-face grid, axis lines, ticks and labels). A camera, plot, series set or color change
rebuilds it, and a dataset replacement clears the caches showing that dataset. Depth ordering is
a painter's algorithm over whole pieces (one bar box, symbol, half line segment, or surface cell
with its wireframe), far to near with series then input order as the tie-break, so no executor
needs a depth buffer; intersecting pieces show the nearer piece whole on top. A surface draws at
most 64 by 64 cells and a pane at most 131,072 triangles; the piece that would cross the bound
and every later piece are dropped. The scene lowers to one `Prim::ColorMesh` plus the shared
polyline and text primitives. Hits, tooltips, accessibility items and focus anchors read the same
cache. The input controller owns orbiting inside the shared press arbitration: a press inside a
3D plot becomes `Orbit3d` past the drag threshold, capture loss or Escape restores the camera
from before the drag, an unmoved press is a layout click, and the wheel, pinch, arrow, `+`/`-`
and Home keys rotate or zoom the camera. V2 state persists the camera bit for bit.
The layout pane blocks financial series and cannot be removed while a layout series is bound.
V2 state stores layout datasets and series in input order with dataset references, preserving
shared input identity and styles. Restore validates the complete layout graph in the staged
engine before installing it; older V2 documents without layout records remain valid. The
browser layout-series catalog returns live handles after restore for subsequent updates/removal.
Title, color and label-visibility patches validate atomically in the layout store; removing
one restored series releases its dataset only after the final bound series is gone.
Layout series visibility is part of the same persisted presentation state. Hidden series
remain in the live catalog and built-in legend but emit no marks or hits, and hiding clears
their pointer selection and accessibility focus. The browser legend toggles that engine state
through the stable layout handle and refreshes on import and presentation changes.
An update to a dataset with no visible bound layout series applies immediately; hiding its
last visible series releases any active transition so the host scheduler can stop.
Each layout series exposes a bounded 512-item accessibility page of semantic stage, node,
and link labels and values; hierarchy totals and Sankey node totals derive once from validated
input into a dataset-owned value cache counted against the store limit. Hover hit JSON and
accessibility pages read the same cached values.
Layout labels use engine-measured typography and ordered-frame text. Treemap names and sunburst
values are Recharts defaults and always paint where they fit; funnel and Sankey labels and
sunburst names are opt-in through `data_labels`. Sankey nodes first try the node rectangle,
then the adjacent column gap. Every backend receives the same text run.
Compatible layout value updates reuse the general chart's fixed monotonic clock, duration,
reduced-motion policy, and browser animation scheduler. The dataset retains its canonical
target while a bounded prior/presentation pair interpolates funnel stage weights, hierarchy
leaf weights, or Sankey link weights; frame geometry and exact hits use that presentation.
An interrupted update starts from the current presentation. A topology or identity change
applies immediately, and expiration, reduced motion, or final series removal releases prior geometry and stops
scheduling. The layout store counts retained transition inputs against its aggregate limit;
updates that cannot reserve motion memory still install their validated target immediately.
Existing financial charts therefore continue to instantiate only `TimeScaleCore` and `PriceScaleCore`
and pay no retained-memory cost for these foundations.

### `aeris_charts_engine` general-chart domain

Each pane has one immutable horizontal-domain binding. Absence of a general binding means
`financial_time` and continues to use the chart's established `TimeScaleCore`; it is the default
initial pane and the domain used by every legacy `add_pane` call. The constructor can instead create
the first pane with an explicit non-financial domain. Continuous, temporal, category, and polar
declarations live in a chart-owned registry that allocates only on first use, is capped at 64 live
entries, uses monotonic internal identities, and releases entries with their panes. Pane moves and
swaps carry the binding. Until compatible general series and axes are installed, financial series
cannot move into a general pane, and V1 persistence rejects rather than silently reinterprets a
general pane. The existing financial frame path never dispatches through the registry.

General axes are chart-owned objects with unique case-sensitive UTF-8 IDs and monotonic internal
handles. Their options retain dimension, resolved placement, scale type, automatic or explicit
domain, direction, visibility, title, bounded tick policy, band padding, zero-line policy, and grid
policy. Validation is atomic: Cartesian X axes must match the pane domain; Cartesian Y axes are
numeric; polar panes accept only angular-category and radial-linear axes; explicit domains must
match the scale and category labels must be unique. Axis count, identity/title bytes, tick count,
category count, and category bytes are bounded and included in engine memory attribution. Pane
moves preserve axis ownership through stable pane IDs. Explicit temporal bounds are ascending epoch
milliseconds within JavaScript's exactly representable integer range. Pane removal releases its
axes. Visible Cartesian axes reserve engine-owned top/bottom plot space and measured left/right strips;
multiple axes stack in insertion order, vertical widths use the existing grow-fast/shrink-on-full-layout
policy, and the resulting rules, titles, and collision-filtered ticks are emitted through the common
`AxisFrame`. Each side may reserve at most 45% of the space remaining after financial axes; complete
strips that do not fit are omitted, preserving a nonzero plot and keeping unscissored axis chrome inside
the chart. Financial strip measurement excludes general-axis labels, which negotiate their own
strips, so an eager empty-chart layout cannot pin a populated general chart to an oversized
financial gutter. Category selection and numeric tick generation are capped at 512 candidates. Explicit
Cartesian numeric, temporal, and category ticks share that cap, reject duplicate or scale-incompatible values,
and retain optional preformatted labels as portable engine state; out-of-view ticks are clipped by
the same transform that places generated ticks and grid rules. Automatic band
and numeric domains now resolve from visible bound general series without rewriting configured axis
options; hidden series stop contributing immediately. Each series' O(rows) numeric scan is memoized in
the general-series registry per axis dimension and scale, keyed by dataset identity and generation, series
kind, and stacking, bounded per series and dropped with the series, so hit tests and frames resolve auto
domains without rescanning unchanged data. A single extreme numeric value expands inward
when outward padding would overflow; logarithmic domains use the adjacent positive value when a
percentage expansion rounds back to the same endpoint. Numeric axes also accept a bounded symmetric
`domain_padding` fraction. Padding expands the base domain in the axis's transformed space, so logarithmic
padding remains multiplicative, while runtime pan/zoom stays independent and reset returns to the padded
base. Nonnumeric axes reject nonzero numeric padding instead of silently retaining it. Continuous X/Y axes execute linear, logarithmic,
or symmetric-log transforms consistently for ticks, geometry, hit testing, and runtime pan/zoom; a
runtime view is independent of the configured/automatic base domain and can be reset without rewriting
axis options. Temporal axes use that same runtime-view contract with whole epoch-millisecond anchors and
emit bounded UTC millisecond-through-calendar-year ticks through the shared `AxisFrame`; locale injection
supplies month names without moving date math into a host or backend. Polar axes map equal-angle
categories and linear radial values through the shared transforms; visible rings and spokes use the
general grid colors and styles and cap output at 512 rules per pane. A visible radial zero ring
uses the shared zero-line color even when ordinary rings are hidden; coincident polar grid rules
are deduplicated in device-pixel space. Cartesian grid and numeric zero-line policies execute
from the same effective domains into the retained pane underlay, below references and series. Axis-local
grid visibility combines with the chart-wide direction style, coincident device-pixel rules are deduplicated,
and an enabled zero line replaces a coincident ordinary grid rule. Grid and zero rules within one device
pixel of a plot edge that carries a visible axis line are omitted, so they never read as a doubled axis.
General axis lines use the canonical whole-device-pixel border width, and the axis-layer converter keeps
any band authored in whole device pixels at that exact size. Financial panes allocate no general
axis storage and retain their established price/time axis output unchanged.

General charts follow Recharts presentation defaults. Automatic linear and radial-linear domains
include zero (logarithmic domains excluded) and round outward to the tightest 1/2/5 tick step that
fits the axis tick count, or five intervals (`aeris_charts_core` `nice_linear_domain`), so the
top data point never sits on the plot edge. Vertical category axes list the first category at the
top (`GeneralAxis::range_reversed`); geometry, hits, grid, ticks, brush, and sync share that range.
Financial price-scale strips, their borders and crosshair tags, and the financial time-axis strip
are reserved and painted only when the chart has a financial-time pane; a general-only chart gives
its plot the full pane. A plot side without a general axis keeps `general_plot_margin` (half an
axis text line plus 2 px, at least 8 px) so edge tick labels and marks stay inside the pane.
Horizontal general axes accept a finite `tick_angle` from -90 to 90 clockwise degrees.
The engine measures projected tick bounds with the host's text metrics, reserves a strip
bounded by 45% of the pane, filters overlapping labels, and emits surviving labels as
ordered rotated-text primitives. Explicit tick labels may contain newline-separated lines;
the engine measures and paints at most four lines, including rotated lines, and measures
vertical-axis width from the widest line. CRLF is normalized before line measurement and
painting while V2 keeps the supplied label. A label too tall for a constrained strip
is omitted while the axis line and title remain. The angle is presentation state in V2 export;
Canvas2D, WebGPU, native and GPUI execute the same frame transform.
A visible polar angle axis shrinks the ring (`general_polar_plot`) to place its category labels
outside the outer ring along each spoke; radius ticks use the same five intervals as the domain.

Category runtime views are bounded index windows over the current configured or automatic registry.
Zoom anchors use a category identity in the visible window, pan advances by a rounded visible-window
fraction, and registry changes clamp the window without retaining stale category strings.

General Cartesian data has a separate engine-owned typed-column store beside `DataLayer`. The first
storage slice accepts numeric, epoch-millisecond temporal, and interned-category X columns plus numeric Y
values, explicit validity, and stable generated or caller-provided row identities. Installation and
replacement validate the complete batch before mutation; NaN/infinity, duplicate explicit IDs, invalid
category indices, mismatched columns, and over-limit dictionaries are rejected atomically. Dataset and
row counts, category bytes, and ID bytes are bounded, and retained capacity is attributed separately in
engine memory evidence. A financial-only chart keeps the store absent and therefore retains zero general
dataset capacity.

The general transition path keeps canonical general datasets at their final values and
retains a separate presentation dataset for shared geometry and exact hits. An opt-in engine
duration (zero by default, at most five seconds) and explicit monotonic millisecond clock sample
updates by stable row identity while the X kind remains compatible. Matched rows can change
validity for Y, error bounds, and bubble size without snapping the dataset. Adding or removing
unused optional columns preserves interpolation of shared values;
new optional bounds begin at the source row value, and a shape-only update with no visible value
change schedules no frames. Matched numeric X values interpolate in `f64`; matched temporal X
values interpolate in epoch milliseconds and round to whole milliseconds, so the shared frame
and exact-hit geometry follow the same sampled position.
For automatic Cartesian category axes, the engine snapshots normalized source and canonical
target band or point positions when a dataset changes. Bound series, reference positions,
ticks, grid rules, linked category coordinates and brush queries resolve through the current axis sample; an
interruption restarts from that sample. Axis motion lives with the bounded dataset transition
and contributes to its retained memory limit. Matched rows that change category retain a
per-row normalized source position and move toward their target category's current axis position;
an interrupted row resumes from its sampled position. Explicit category domains keep their fixed
order while allowing these rows to move between fixed slots. An automatic axis keeps departing
category labels in the bounded presentation registry until the row move ends, then resolves its
canonical target registry.
Pie row reordering retains normalized source and target slice bounds by stable identity in the
same bounded dataset transition. The ordered frame and exact-hit path sample those bounds from
the engine clock, including an interrupted reorder; overlapping moving slices hit in their
paint order. Outside a reorder, pie hits keep the cached angular binary search.
Automatic angular category axes use the same normalized source and target motion for spokes,
polar-area sectors and radial-bar rings; radial bars convert each sampled angular slot to its
normalized ring slot. Matched rows that change category retain their sampled
angular source as well. Moving sectors use their shared frame geometry for exact hits; static
sector hits keep their indexed path. A same-count radar reorder morphs radial values on fixed
spokes, sampling current radii on interruption. When the category count changes, radar forms a
bounded sorted union of source and target spoke angles, samples both polygon boundaries on those
rays, and morphs the radii. The added rays lie on the old or new edges at the respective endpoints,
so fill area and exact hits do not jump at entry, exit or interruption. Auxiliary rays carry hit
ownership but emit no duplicate labels or point markers. The frame omits collinear auxiliary
outline vertices so their device-pixel encoding cannot change the source stroke at transition
start. Radar motion captures each radial axis domain before data replacement, keeping source
radii aligned with an automatic scale even when incoming values expand its target domain.
Moving radar vertices directly can collapse a positive polygon when categories cross; static
and same-count radar keep their constant-work equal-spoke hit path, while the ordered union uses binary search. Ray sampling
returns an exact spoke radius at a spoke before evaluating neighboring edges, avoiding a floating
point miss at a concave vertex. Polar contexts allocate sampled sector bounds only while an
angular transition is active.
The GPUI structural fixture runs pie, radar, polar area, and radial bar through the same ordered
frame used by Canvas2D, including zero and missing rows. The GPUI window-capture harness also
contains deterministic pie/donut, radar, polar-area, and radial-bar mesh fills and checks four
flat interior samples against native rasterization at the window's actual device scale. The
Windows gate also bounds the edge residual to 2% of pixels and 128 channel values. The 1.25×
official-window capture measured 2,672 differing pixels of 225,000, with a maximum channel delta
of 101; all four interiors matched within one channel. Other device scales and platforms retain
their existing structural and platform-specific capture checks.
The Chromium polar pixel fixture compares the four families through Canvas2D and SwiftShader
WebGPU under the configured browser device scale. Uniform filled interiors agree within one
channel value; family-specific bounds cover measured antialiasing residuals at curved edges and
the radar outline.
V2 and study V3 chart state persist the duration setting; restore starts at the final canonical
values and never resumes an in-flight transition. A configured duration selects V2 before general
data is installed unless study bindings require V3. Legacy V1 state restores the default zero
duration.
New rows enter from zero value, while numeric and temporal horizontal error bounds begin collapsed
at the new X coordinate. Removed rows remain only in a bounded presentation union, shrink toward
zero in source order, and never resolve to canonical hits; category slots stay present until the
exit ends. Interruption samples that union, so a returning row resumes from its current value.
For a matched row whose Y changes between missing and valid, the same presentation row blends
from or toward zero and changes visibility at the corresponding clock endpoint. Transition updates
and replacements, including zero-duration and reduced-motion snaps, invalidate dataset geometry
caches, including scatter indexes, so a final canonical generation cannot reuse an interrupted
presentation cache.
Matched error bounds and bubble sizes use the same visibility timing: Y bounds collapse to the
row value, horizontal bounds to its X coordinate, and bubble size to zero while entering or
exiting validity. Invalid payload values never enter the interpolation.
The retained path admits at most 16,384 presentation rows per dataset and at most 4,096 when a
bound polar family uses the dataset; a larger union applies the target immediately. Numeric and
temporal X plus value channels interpolate from presentation, automatic numeric domains track the
sample, interruptions start from the current presentation, and reduced motion snaps to the target.
Identical visible presentation and target values do not schedule frames; raw payload changes behind
missing Y, bounds, or size are ignored for scheduling. The engine retains at most 16 active datasets
and 8 MiB of presentation payload, attributed to general data memory usage. The browser package pins its monotonic clock
before each general data update, starts its existing animation loop only while the engine requests
frames, and forwards reduced-motion changes live so an active transition snaps immediately.
Fixed-clock frame and hit fixtures cover polar and Cartesian families; browser fixtures verify
public scheduling, interruption, and reduced-motion behavior.

General datasets also own sparse, validated per-row CSS color and point-symbol overrides. Object rows and typed
column metadata enter the same atomic replace/upsert path; explicit-ID updates replace the affected
override, front retention remaps surviving indices, and V2 snapshots persist canonical RGBA colors.
Frame construction resolves an override at each emitted mark before backends receive ordered
primitives. Path strokes keep their series color while optional point markers can vary in color
and symbol per row; scatter exact hits use the same row symbol as the frame, while bubbles retain
their area-scaled circle contract;
bars, points, error bars, boxes, and heatmap cells use the row color when present.

The released Phase 2 Cartesian bindings are category-band columns, horizontal bars, box plots, category/category
plus numeric/numeric and temporal/numeric heatmaps, numeric XY scatter/bubble marks, numeric/temporal/category
error bars, `xy_line`, `xy_area`, `range_area`, category-band `range_bar`, linear
`histogram`, and category-band `waterfall` and `bullet`. General
series have monotonic chart-local identities, stable pane/axis/dataset ownership, bounded title/color
state, and lazy registry allocation. Populated axes and datasets cannot be removed out from under a
series, and a pane containing a general series cannot be removed until that series is detached. Visible
column series contribute their category union and finite valid Y values to automatic domains; the zero baseline participates in the Y
domain. Horizontal bars reuse the same category/value dataset but bind the numeric value scale to X and the
category band scale to Y; category Y autoscale is engine-owned and the numeric X zero baseline participates in
autoscale. Bar layout options carry bounded `group_id`/`stack_id` state without creating renderer-specific
primitives. Visible members of one group subdivide each category band, while one stack consumes one group
slot. Normal stacks accumulate positive and negative values independently from zero and contribute their
summed category extents to the oriented numeric-axis autoscale; percent stacks follow d3/Recharts `expand`: each
value divides by its position's signed total, all values share one running boundary, and the automatic domain is `0..1`. Horizontal stacks apply the same rules on numeric X; vertical stacks apply them on numeric Y.
Positive-only stacks retain negative source rows but omit their marks and domain contribution.
Cumulative stacks add signed values onto the preceding boundary in series order; numeric autoscale
includes every intermediate prefix, and only the final nonzero bar mark in each category receives
exposed-end corners.
Silhouette stacks share that signed accumulation but shift the starting boundary by minus half
the final total per category or exact X identity. Autoscale includes the shifted baseline and every
shifted prefix, including mixed-sign overshoots.
  Wiggle stacks share the cumulative signed layer order and shift each baseline by weighted
  adjacent-position changes; zero-total positions hold the preceding baseline. The category axis
  or sorted exact X positions define adjacency. Automatic domains and geometry use the same offsets.
The same policy applies to category bars and X-aligned areas.
Stack membership requires the same pane, group, axes, orientation, and stack mode.
The existing general-series order controls both stack accumulation and paint order; an atomic
reorder recomputes stacked geometry without changing data identity and persists in V2.
Columns, horizontal bars, and range bars apply bounded CSS-space `bar_gap` and `bar_max_width`
within their category slots before frame emission and hit testing. Columns and horizontal bars
additionally carry a bounded corner radius; shared
frame construction emits rounded rectangles only at exposed stack ends, clamping radii after
device-pixel conversion so joins remain square on every executor. Range bars retain square ends.
Missing rows remain queryable and accessible but emit no mark or stack contribution. Bar geometry is computed once
in shared CSS-space semantics, reused by frame painting and exact/nearest hit testing, then lowered to
ordinary ordered `Rect` or `RoundRect` primitives. Bar families may also use the persisted
`fill_gradient` colors: square marks emit integer-bounded `GradientRect`, exposed rounded ends emit
`GradientRoundRect`, and a per-row color takes precedence. Every executor samples the same
top-to-bottom ramp over each bar's own bitmap bounds; bar stops retain their CSS alpha, while
area stops continue to scale by `fill_opacity`. Bounded tooltip and accessibility snapshots come
from the same rows.
Scatter binds independent continuous numeric axes, validates logarithmic positivity, clips geometry to
the runtime view, and lowers persisted circle, square, diamond, or triangle symbols to existing ordered
primitives. Path point markers share the same symbol contract; bubbles remain area-scaled circles. Exact
hits follow each symbol boundary. The lazily rebuilt scatter screen-space grid is keyed by dataset
generation, plot geometry, axis domains/transforms, direction, and point radius; grid
cell count is capped, retained capacity is attributed to engine memory, and exact/nearest hits inspect
only intersecting cells while preserving stable series/row tie-breaking. Bubble reuses that point/index
contract with a required typed size channel, square-root area-to-radius mapping clamped to the shared
point-radius bound, and queryable zero/missing sizes that emit no mark. The size channel participates in
atomic replacement, explicit-ID updates, bounded retention, accessibility, tooltip snapshots, memory
accounting, and V2 persistence. `xy_line` and `xy_area` reuse the same
general dataset/axis ownership across continuous numeric, temporal epoch-millisecond, and category
band/point X domains. Missing rows split path runs by default, while persisted `connect_missing`
can bridge them without removing their queryable identity. Transform-invalid rows always remain hard gaps.
Their persisted `linear`, legacy horizontal-then-vertical `step`, explicit `step_before`,
`step_middle`, `step_after`, Catmull-Rom `curved`, bounded shape-preserving `monotone`, and
natural cubic `natural` (zero endpoint second derivatives)
interpolation policy
travels on the ordered frame primitive and drives both shared lowering and exact/nearest hit geometry.
Natural expansion solves both media-space coordinates once per run and caps each interval at 16
segments, sampling short chords when neighboring knots bend them visibly; aligned band boundaries
share each interval's sample count and X coordinates.
`xy_line` lowers each run to the shared point pool plus ordered `Polyline` primitives. `xy_area` adds an
ordered `AreaFill` before the matching stroke; its default zero baseline is clamped into linear/symlog plots and
falls back to the lower-domain plot edge when a logarithmic Y axis has no zero coordinate. Unstacked
areas can instead use an explicit numeric baseline or the effective Y-domain minimum or maximum;
the resolved media-space baseline drives both fill construction and exact hits. Stacked and ranged
areas use their own lower boundary; stacked areas retain valid dormant explicit or policy
baselines so removing the stack restores the selected unstacked baseline. Ranged areas reject
nondefault baseline options. A persisted,
bounded fill opacity preserves the default 3:1 top-to-baseline gradient and scales stacked/range bands from
the same value. `xy_area` and `range_area` may instead persist two validated CSS colors for the
ordered `AreaFill` or `BandGradientFill`; each stop's alpha is multiplied by fill opacity in shared
frame construction. Gradient bands retain the coupled boundary geometry. GPUI paints their exact
core bounds and separately remaps the edge fringe stops; Canvas2D and WebGPU sample that same
vertical extent. Line hits use
segment distance, while area hits include the filled trapezoid and both preserve the closest endpoint row
identity. When `xy_area` has a `stack_id`, visible members with the same pane, X/Y axes, stack ID, and stack
mode, interpolation, and missing-row connection policy align by exact numeric, epoch-millisecond, or
category X identity rather than row position. Positive and negative values accumulate independently;
percent mode normalizes each sign independently to `+1`/`-1`.
Cumulative extents participate in Y autoscale, and each layer becomes a variable-bound `BandFill` between
the preceding stack boundary and the new cumulative boundary while retaining the upper area stroke and row
interaction identity. `range_area` adds bounded typed low/high columns beside the same X domains, rejects inverted
complete bounds atomically, treats either missing or transform-invalid bound as a run break, and emits one
ordered `BandFill` plus its two boundary polylines from shared geometry. Band hit testing returns the nearest
contributing row, while tooltip/accessibility snapshots expose both bounds. Replacement, explicit-ID updates,
retention, memory accounting, and V2 persistence keep both channels aligned. `BandFill` carries the same
interpolation policy as its boundary strokes; shared coupled expansion chooses one bounded subdivision sequence
for both edges so Canvas2D, WebGPU, GPUI, native painting, and band hit testing cannot open seams or disagree.
Numeric and temporal
`error_bar` support four independent optional bound channels around center XY values; temporal X
centers and bounds are validated whole JavaScript-safe epoch milliseconds and contribute to temporal
autoscale. Category band/point error bars center on a category and keep only the two Y-bound channels.
The engine validates bound ordering atomically, excludes absent-center rows from marks and bound autoscale,
and computes stems, caps, center circles, hits, labels, snapshots, and accessibility from one shared geometry
path. Ordered `HLine`, `VLine`, and `Circle` frame primitives keep executor semantics identical; bound
validity, explicit-ID updates, retention, memory accounting, and V2 persistence remain aligned.
Category-band `box_plot` reuses the aligned general dataset with five ordered numeric statistics:
`min`, `q1`, `median`, `q3`, and `max`. Complete rows validate that order atomically; incomplete rows
remain queryable/accessibility-visible but emit no mark and do not affect autoscale. The outer whiskers drive
numeric-Y autoscale, including logarithmic positivity checks across all present statistics. One shared CSS-space
geometry path computes the IQR rectangle, median, whiskers, caps, labels, and exact/nearest hits, then lowers them
to existing `Rect`, `HLine`, and `VLine` primitives for every backend. The shared frame accepts
persisted interquartile fill and median colors plus the series stroke width while preserving the
default box style. Tooltip/accessibility snapshots expose
quartiles separately, explicit-ID updates and bounded retention preserve aligned statistics, and V2 persistence
round-trips the complete five-number summary without reinterpretation.
`histogram` stores one-dimensional samples in a `Values` dataset (the Y column plus validity) and
bins them in the engine (`general_histogram.rs`), so every host and executor paints identical
bins. Binning is bounded to 1000 bins and validated atomically when options, replacements,
explicit-ID updates, or compositions change; a per-series cache keyed by dataset generation and
options holds the computed edges and heights and is attributed to engine memory. Bins lower
through the column rectangle path and are addressed by bin index in hits, selection,
reconciliation, tooltips, brushes, and accessibility. A histogram-only X axis autoscale spans
the outer bin edges; Y autoscale includes zero and the tallest bin. V2 persistence stores the
samples and binning options, never derived bins.
G9 business families reuse the category general dataset and the bar slot geometry. `waterfall` and
`bullet` are general kinds with their own dataset inputs (`GeneralDatasetInput::WaterfallCategory`
with a per-row step role and `BulletCategory` with aligned target, comparative and three band
columns) because their rows carry data no existing contract holds. The engine derives waterfall
running totals in one O(rows) pass (`general_waterfall_rows`), and a missing relative step leaves
the total unchanged; frame paint, exact hits, value-axis autoscale, tooltips and accessibility all
read that pass, so bar extents never come from a host. Bullet geometry splits each category slot
into full-thickness bands, a half-thickness comparative, a third-thickness measure and a target
marker, all lowered to ordered `Rect` primitives. Lollipop and dumbbell are a `GeneralBarMark` on
`column`/`horizontal_bar` and `range_bar`; they reuse those kinds' slots, domains and data and only
change the painted mark and the hit distance (stem plus symbols). Slope and bump are `xy_line`
options: `end_labels` collects first/last point labels per pane and spreads each side to a fixed
gap inside the plot after all series paint, and `rank` replaces plotted values with dense or
competition ranks computed across the visible ranked lines of the same pane and axes
(`general_series_ranks`). A Y axis holding only ranked lines autoscales to `0.5..N + 0.5` and
defaults to top-down. Ranks are derived on demand and never persisted; V2 stores the raw values,
step roles, bullet columns and the new options. Rows expose the derived values through
`GeneralRowDetail` in tooltip and accessibility snapshots.
G11 statistics families ship only in the complete build. `general_stats.rs` owns the shared
statistics in data space: Gaussian and Epanechnikov kernel density with Scott, Silverman, or
explicit positive bandwidths (the rules scale by the Epanechnikov kernel canonical constant),
sorted-sample quantiles, ECDF coordinates, Acklam inverse-normal Q-Q coordinates, marching-squares
contour bands, and d3-hexbin axial-offset binning with an auto-raised radius that keeps cells
within the bin cap. `general_stats_geometry.rs` lowers those models to CSS-space frame geometry
behind a cache keyed on the dataset generation, options, and — only for the pixel-space kinds
(strip, beeswarm, dot plot, hexbin) — the pane extent, so pan and zoom reuse cached marks while a
resize recomputes. The twelve kinds are unconditional enum variants gated at creation by
`requires_complete_build()`, so the standard build fails atomically with `unsupported_operation`
(typed as `complete_build_required` at the package boundary). Everything only those kinds consume
compiles only with the `complete` feature: the statistics modules, `GeneralStatsOptions` and the
`stats` field on series options, matrix columns in the dataset, the stats row detail, and the
matching WASM option parsing and persistence fields. In the standard build the engine rejects matrix
datasets (create, replace, upsert, compose proposals, and V2 restore of `Matrix` X columns) and the
WASM boundary rejects a `stats` options object, both with the same typed error and before any
state changes; V2 state that only carries default `stats` objects on shared families still restores
because the standard build ignores the field. The standard module stays within 10 KB of the
pre-G11 size. Category-sample kinds (violin, ridgeline, strip, beeswarm, dot plot) reuse the
category/value dataset; density, ECDF, and Q-Q reuse the histogram values dataset; hexbin and
contour reuse numeric XY rows; parallel coordinates and scatter-plot matrices introduce
`GeneralXyInput::Matrix`, bounded at 2..8 fields and 512 rows, whose columns live outside the X/Y
channels with column 0 mirrored into the value column for row bookkeeping. Synthetic marks —
violin silhouettes and quartile overlays, density and ECDF grid points, hexbin cells, contour
levels — are addressed by generated row identities in hits, selection, tooltips, and
accessibility, whose detail payload reports `{ count, min, max }`; parallel-coordinates and
scatter-matrix marks address the real rows. V2 persistence stores the samples and the `stats`
options, never derived models, and a `stats` patch replaces the whole option block like
`histogram`.
`heatmap_grid` keeps one aligned dataset across all supported Cartesian coordinate variants. Category/category
heatmaps add a second engine-owned category dictionary/index column for Y; the existing category X column remains
the X registry and the ordinary numeric value/validity column remains cell intensity data. Continuous numeric and
temporal X heatmaps instead add one aligned numeric Y-coordinate column while reusing the ordinary numeric/temporal
X column. Category registries validate, merge, remap, trim, and compact inside the same atomic update transaction.
Automatic domains union category registries or numeric/temporal coordinate extents as appropriate. One shared cell
geometry path maps band grids so each cell fills its whole category step around the band center (axis band
padding places ticks, never gaps) and infers numeric/temporal cell boundaries from neighboring coordinate
centers, derives deterministic normalized value intensity from visible valid cells or a persisted
finite increasing `heatmap_value_domain`, then interpolates optional CSS low/high color endpoints
in the shared frame (retaining the existing default palette), and drives exact/nearest rectangle
hits and labels, and lowers every cell to the ordered `Rect` primitive with the shared 1 CSS px background
seam (cells too small to spare it stay solid). Missing values remain queryable and
accessible but emit no cell. Tooltip/accessibility snapshots expose both X and Y labels, explicit-ID updates and
retention keep coordinate/value channels aligned, and V2 persistence round-trips every heatmap coordinate shape.

General interaction/configuration state stays in the same engine registry. Shared tooltip snapshots group visible
rows by the anchor row's exact horizontal datum in stable series/row order, including duplicate-X heatmap cells.
The transient general brush converts host CSS-pixel endpoints immediately into semantic numeric, temporal, or
category ranges, returns bounded selected row identities, and reprojects from semantic values after view changes.
An armed general brush axis routes mouse and single-touch pane drags through the shared engine input
controller. Motion updates only the semantic range; selected-row enumeration happens when a host
requests a snapshot. Capture cancellation restores the prior range, and touch drag ownership keeps
the browser's page-scroll arbitration from taking an active brush. The public browser brush
control binds that axis once and presents native buttons for full-range selection, semantic
endpoint steps, and clearing. The engine owns transformed numeric/temporal steps and category
identity steps; one bounded input event notifies the browser after a gesture commits or cancels,
so the controls update without polling or reimplementing the gesture.
The engine also accepts a validated semantic brush range directly. React controlled brushes use
that operation to apply a parent value and restore it after an unaccepted gesture; uncontrolled
brushes retain engine state and report bounded snapshots. No host converts a controlled value
through pixels.
General reference lines, dots, and regions bind explicit axes and lower into existing shared primitives.
A region maps any omitted X or Y endpoint to the current plot edge, so pan, zoom and resize
need no host-managed reference mutation. Each reference independently declares whether
its values extend automatic domains. Reference lifecycle and V2
persistence are engine-owned, while brush/hover/selection remain transient and are not serialized.
Validated reference option replacement retains the reference identity and ordered frame slot;
failed replacements leave the prior reference and its domain contribution intact.
The release perf harness
constructs its 100k-point general-only line, mixed-general dashboard, and numeric error-bar
targets with a single continuous-domain pane and asserts that no financial series or extra pane
is present. The line target has a 16.67 ms frame budget and 8 ms nearest-hit budget.
It also keeps the current line, area, range, scatter, and bubble paths in one 100k-row mixed-general
target with the same frame/hit budgets and a 12 MiB retained-memory ceiling, then measures one engine
containing 50k financial bars plus a 50k-point general range pane against the frame budget and a 16 MiB
retained-memory ceiling. A separate 100k-row numeric error-bar target enforces the same frame/hit budgets
and a 16 MiB retained-memory ceiling. Financial-only, general-only, and combined execution therefore have separate
enforced evidence rather than unbudgeted performance claims. The official release browser benchmark also includes
a five-series/100k-row general-only dashboard and a separate two-pane workload with the same
general rows plus 20k financial candles. General-only startup through the next rAF has an absolute
2,000 ms p50 ceiling and its largest single synchronous construction or data-install WebGPU vertex
upload has a 96 MiB p50 ceiling; the release workflow evaluates these through the same versioned
`budgets.json` policy as artifact-size ceilings. The benchmark also records cumulative uploads across
those repaints, then samples 30 warmed unchanged repaints for steady-state frame CPU, allocation, and
upload. Separate general-only and mixed lifecycle scenarios repeat create/load/destroy cycles and record
WASM linear memory and whole-page retention, as the financial lifecycle scenarios do.
Dataset replacement remains atomic against every bound series and cannot change a bound path/scatter/bubble
X kind or drop a bound bubble size or range low channel. Canvas2D, retained
WebGPU, GPUI, and the native tiny-skia rasterizer consume the same frame contract; grouped/stacked columns
reuse the already-covered ordered `Rect` executor path, bubble reuses scatter's already-covered ordered
`Circle` executor path with per-row radii, stacked area reuses the range-band `BandFill` path, and column,
scatter, line/area, and range-band paths have direct executor
coverage.

The browser package exposes these general slices through the common chart lifecycle. Domain-aware pane and
axis handles remain thin mutations over engine state. General-axis browser handles carry the engine's
monotonic handle token as well as the user-visible axis ID, so removing and recreating an axis with the
same ID stales the old handle instead of retargeting it; V2 restore likewise rejects charts that already
issued a general-axis handle rather than recycling that identity. Object rows are normalized once into numeric or
epoch-millisecond temporal, or interned-category columns; typed input crosses the WASM boundary as bulk arrays, while optional string or
numeric identities cross as one bounded JSON vector. A general-series handle owns one engine dataset and
removes it transactionally after detaching the series. Pane enumeration and chart series-lifecycle events
include general handles without making financial primitive helpers reinterpret them. Tooltip, shared-tooltip,
bounded accessibility, exact/nearest hit, brush, reference-component, and legend state come back from Rust. The legend snapshot is derived
directly from the live series registry in stable engine order, optionally filtered by pane, and retains hidden
series with their visibility state rather than maintaining a parallel host registry. Shared tooltip grouping,
semantic brush selection, and reference domain extension likewise do not create browser-owned semantic mirrors.
For pie, polar area and radial bar, that snapshot also carries positive sector rows with their
dataset labels, values and exact frame fill colors. The engine caps entries at 32 per series and
512 per snapshot and reports truncation; zero and missing values have no swatch. Browser legend
data changes refresh this snapshot, while hidden series retain their slice labels. Slice entries
are descriptive; series visibility remains the legend's action.
The browser package's `create_general_legend`, `create_general_tooltip`, and
`create_general_brush_controls` present those snapshots as default DOM controls. Legend buttons
are borderless with rounded pill markers and mutate stable series handles; the tooltip follows engine-arbitrated crosshair hits; brush buttons
call semantic engine operations. Hosts attach and detach these DOM components, and may supply
localized labels, language attributes, and display formatting. The DOM tooltip uses the financial
tooltip's `.aeris_charts-tooltip` structure on one surface tone (no tinted header band, unlike the
financial tooltip) with a vertical bar in the snapshot's engine-resolved row color, wraps long
content inside the host bounds, and hides the engine-drawn general tooltip while at least one DOM
tooltip is attached, restoring the prior `generalTooltip.visible` value when the last detaches. The shared accessibility sweep leaves these package-owned interactive
components keyboard reachable even when mounted inside the chart host. DOM tooltip content is
outside the ordered frame and frame-image exports;
engine-rendered marks, references, and labels remain in that export path.
Axis and series handles mutate visibility in place through the engine registry, preserving handle, data, view,
selection, and ordering identity while shared invalidation updates domains, hits, legends, persistence, and frames.
Their browser `apply_options` transactions also update mutable axis configuration and series presentation in
place after validating the complete candidate. General-series rebinding commits through that same engine
transaction only when the target pane has equivalent horizontal-domain semantics and its X/Y scale types match;
kind and dataset identity remain structural. Invalid candidates leave the live object unchanged.
The engine retains finite dormant point radii (including legacy zero), bounded line widths, and
valid dormant line styles, even when markers or the relevant stroke are not painted. Active
scatter and path markers enforce the current point-radius bounds; an error-bar radius of zero
keeps legacy capless stems. This preserves partial-patch toggles and earlier V2 state without
relaxing active-kind checks or atomic invalid updates. The general
registry is also the single ordering owner: exact global or pane-local permutations update paint, legend,
hit-test, React keyed-array, and persistence order while leaving other panes' relative order intact. React uses
these mutations for ordinary prop and order changes and releases a new pane or series if initial data installation
or a readiness callback throws.
Browser installation snapshots only the host declarations it may own: `role`, `aria-label`, and the
inline `position` value and priority. Failed installation and ordinary disposal restore a declaration
only while it still has the package-assigned value, so pre-existing declarations return and later
consumer changes are preserved.
The browser structured tooltip and accessibility date strings call the chart's shared crosshair
time formatter. That engine path owns the configured IANA time zone, date pattern, locale month
names, and optional host formatter callback; the tooltip's data lookup remains engine-owned.
Financial accessibility summaries still traverse their host series data for min/max and
change, while general series use bounded engine accessibility snapshots.
The shared browser accessibility
controller recognizes financial and general handles but keeps their navigation math separate: financial
series continue to query the time scale, while general series page through at most 512 Rust-owned
accessibility rows at a time. The controller remaps its active handle by series identity when engine order
changes, rather than retaining the old array position. General keyboard focus is a distinct engine interaction target rather than
an alias for hover or primary selection; explicit row identities follow reordered replacement batches,
generated batch-local identities clear, and the shared frame paints the same focus chrome for every
executor. Scatter and continuous-numeric `xy_line`/`xy_area` keyboard zoom mutate their bound general X
axis rather than the financial time scale; category/temporal path navigation remains row-oriented without
inventing an unsupported axis zoom.
Generated row
identities are encoded as decimal strings at the JavaScript boundary so their full `u64` identity is not
rounded. The ordinary browser pointer path feeds exact general hits back into engine-owned transient
hover and primary selection. Interaction targets retain row identity rather than formatted coordinates:
explicit identities follow reordered replacement batches, while generated batch-local identities clear.
Explicit-ID incremental batches update existing rows and append new rows in the shared dataset store;
an optional per-call row limit trims the oldest rows and prunes unused category labels. Validation
precedes mutation, and interaction targets reconcile against the retained identities.
The shared frame emits the corresponding mark chrome, so Canvas2D, WebGPU, GPUI, and native executors
receive the same presentation without host overlays. Opt-in numeric value labels are placed in
the shared frame with deterministic collision rejection and per-pane emission/work ceilings; executors
receive ordinary ordered text primitives. Sparse, bounded custom row labels live in the dataset
store and participate in the same validated replacement/upsert/retention transaction as X/Y data;
tooltip and accessibility snapshots expose their text without replacing raw numeric values. General
chart persistence uses schema V2 for pane domains, axes, datasets, labels, series bindings, and chart
options while financial-only exports remain V1-compatible. V2 restore stages the complete document
against its persisted initial topology, then atomically replaces a compatible fresh financial-default
or matching general-first target. A general-only document installs no financial data or series;
mixed documents place the fresh default financial series on the restored financial pane. Restore
rehydrates browser general-series handles without persisting transient hover, selection, or keyboard focus.

Financial OHLC rows and the current viewport are host/runtime state outside V2; the host supplies
those rows again after a mixed restore. A browser fixture verifies mixed financial, Cartesian,
polar, and layout state, family hits, and later updates after this reattachment.

`ChartOptionsStore` keeps typed options canonical for engine and frame reads and retains the raw JSON
object only for boundary-compatible deep merges and serialization. An option patch is merged and
validated once at mutation time; frame construction borrows the typed value without cloning or
deserializing JSON.

Style reset is also owned at this shared boundary. `ChartEngine::reset_style_to_defaults()` restores
canonical chart and live-series presentation in place, including semantic unset/follow values, while
preserving data, pane/scale topology, drawings, indicator bindings, histogram up/down coloring
policy, price formatting, and all time/price view state. Price-scale mode, ranges, margins and
layout constraints are not style reset.
Advanced-series semantic geometry and footprint aggregation/representation likewise survive while
their colors, strokes, fills and other visual styling return to Aeris defaults. The browser passes
its selected light/dark theme through the WASM boundary because theme selection is package state.

`aeris_charts_core` must not depend on a window system, browser, GPU, or host application.

### `aeris_charts_indicators`

Pure technical-indicator calculations over numeric slices. Warm-up gaps are explicit. The engine presents each built-in runtime with a source slice beginning at its first valid selected input; the indicator crate computes warm-up from that row, without treating prior missing rows as samples or previous bars. Alongside clean full-recomputation functions, it owns the explicit per-formula rolling state used for append, current-bar replacement, and rebuild-from-index. Dense EMA, RSI, and ATR-family computations share gap-aware steps: whitespace source rows emit no value without advancing their states; the next valid row uses the last valid close/bar and warm-up counts valid samples. An OHLC indicator skips a row when one of its required price fields is non-finite, not when a finite high is below a finite low; range-only indicators do not require a close. Batch Keltner and its incremental state use the same per-bar step. StochRSI windows count valid RSI samples, and recursive MACD signals advance only on valid lines. Bounded-window formulas retain no source-length state and recompute each appended or replaced row from only its own window or lag rows; recursive formulas retain tail state and one checkpoint per 1,024 source rows, then recompute from the nearest prior checkpoint after a historical correction. StochRSI (its RSI window) and MFI (the last valid typical price before its window, which may precede any length of whitespace) keep that carried context in the same checkpointed tail state, so no update walks back across a whitespace run. Pivot Points checkpoint the current UTC day's open/high/low/close and the last completed day's levels, so a live row that crosses a day boundary rolls the levels over without rescanning history. A live append or tip replacement therefore reads and re-emits a number of rows set by parameters, never by history length, for every built-in kind. Sparse checkpoint vectors are copy-on-write so hosts can transactionally clone recursive state without deep-copying retained history during ordinary tail work. Host-neutral indexed EMA, ATR, session-VWAP, RSI, MACD, and Stochastic states accept callback-provided optional samples so non-chart Rust hosts can lazily convert only the canonical rows replayed for a dirty suffix. `None` is a hard reset in these separate host-owned indexed states; recursive replay may begin at an earlier sparse checkpoint while writers receive only the requested suffix. Stochastic additionally retains only bounded tail `%K` windows needed for `%D` tail replacement; its windowed high/low scan remains bounded by the configured `%K` period rather than source-history length. Derived values use short-lived transfer buffers that move into or update the engine's canonical output series and are capped after partial repairs. This crate does not know about charts, panes, rendering, WebAssembly, or GPUI.

Dense OBV, VWAP, TWAP, and VWAP bands carry cumulative totals across source gaps. CCI, Donchian, CMF, MFI, and Squeeze Momentum instead remain blank while a source gap is in their rolling window and recover when it leaves, including zero-volume CMF windows. Squeeze Momentum evaluates Bollinger Bands vs Keltner Channels (SMA close ± SMA true range) and OLS linear-regression momentum over a bounded window with zero persistent checkpoint state, emitting both the momentum histogram and zero-line squeeze-state flags. MFI compares the first post-gap flow with the last valid typical price. Stochastic keeps its ordinary physical window blank across gaps, but its flat-window %K carry tracks the last k valid bars with bounded monotone extrema queues, so the first recovered flat window agrees with the compacted series; sparse checkpoints retain those queues for repairs. Volume-only oscillator inputs are masked at a missing bound source row, without changing separately missing volume semantics. Every built-in output at an interior source gap is whitespace, including stepped swing levels; session and structural scanners otherwise retain their own confirmation rules.

Visible-range volume profiles use a pure two-pass OHLCV bin calculation in this crate: uniform high/low overlap, bullish/bearish volume split by candle direction, deterministic point of control and contiguous value area, `O(visible bars + rows)` work and at most 512 rows. It does not claim tick-at-price accuracy.

For previous-period levels and ADR levels, valid rows are the only observed period data. A wholly whitespace UTC day, week, month, or host session publishes no new aggregate; the next valid period retains the last observed period's levels just as if those rows were absent. ADR levels maintain a bounded rolling window of the previous `period` completed sessions' ranges and project `session_low + ADR` and `session_high - ADR` with `ADR H`/`ADR L` tags and disconnected per-session segments. Whitespace rows themselves emit no levels. Session high/low and opening range instead develop only from their current session's valid rows.

### `aeris_charts_engine`

The headless owner of chart behavior and mutable chart state. It owns series, panes, scales, workspace layout, drawings, hit testing, interaction models, indicator bindings, price lines, and frame construction.

The engine also owns every chart-generated display text through one `ChartLanguage` (`aeris_charts_core::language`, English by default; `set_language` selects English, German, Spanish, French, Portuguese, Russian, Hindi, Simplified Chinese, Japanese or Korean, and `ChartLanguage::from_tag` maps a BCP 47 tag's primary subtag case-insensitively, unknown tags to English): indicator titles and output labels, drawing settings-schema labels and anchor names, the trading overlay, measure and countdown text, legend fallbacks (O/H/L/C labels, "Series n", collapsed-row counts), general-chart tooltips, and placeholders. The core crate owns the per-language built-in month-name tables, numeric date pattern and weekday initials beside the time formatter, and each language's CLDR plural rule (`ChartLanguage::plural_category`, integer counts only). Every other string is a key of the compiled text catalog under `crates/aeris_charts_engine/catalog/<language>/<area>.lang`: the engine's `build.rs` compiles it into typed `text::<area>::<KEY>` constants (a `Phrase` without placeholders, a `Template` with `{name}` placeholders, a `Plural` with one form per CLDR category) backed by static per-language tables, and `text.rs` holds the few functions that fill placeholders. English is the reference; the build fails unless every other language carries exactly its areas and keys, the same placeholders and the plural categories its grammar needs (`one`/`other` for the Latin-script languages and Hindi, `one`/`few`/`many` for Russian, only `other` for Chinese, Japanese and Korean). The `complete` area is validated in every build but compiled only with the `complete` feature, so its keys never become dead code in the default build. Every language is fully translated; the Chinese, Japanese and Korean catalogs carry only the `other` plural form. Host-supplied strings (series titles, drawing text, category labels) are never translated, and an indicator title the host overrode survives a language switch. Persisted identifiers — series kinds, drawing property names, enum values, output names, wave-degree ids — never come from the catalog and stay English in every language; English output labels equal the persisted output names. State restore generates indicator titles in the target chart's current language, and a language switch re-measures text and invalidates every frame.

Volume-profile indicators bind an OHLC price series to a separate scalar volume series by exact timestamp. The engine owns at most 16 distribution handles, their options and bounded bin caches in native primitive state. Before frame construction (or an explicit snapshot read), it refreshes only profiles whose source generations, visible source-row interval, bin parameters or minimum price move changed. Removing either dependency removes the handle. Shared frame geometry stacks bullish and bearish volume within each row, anchors every row flush to the source pane's right edge, uses stronger row colors for the value area, and draws only the solid POC marker without extending autoscale; every executor consumes those same ordered primitives. These price distributions have no synthetic time-series output and are runtime-only, outside V1 scalar-indicator workspace persistence. Hosts recreate them after restoring data.

The B7 profile query path reads either the canonical classified tape or OHLCV candles through the
engine. A tape profile retains bid, ask, unknown and delta volume by tick; a candle profile marks
its approximation. Periodic profiles and TPO consume ordered, disjoint UTC boundaries supplied by
the host. Adjacent periodic boundaries with the same session identity form one composite profile;
gaps contribute no rows or developing points. Naked tape levels stop at the first later trade on
the same tick; candle levels stop when a later OHLC range contains the exact price.

The browser package exposes these engine queries through WASM and installs bounded periodic
profile presentations on a price series. The engine computes each host-defined period from
canonical candles or tape, retains the source binding in native primitive state, and lowers
bid/ask, delta or total bars with POC and value-area markers into that series' shared frame layer.
Presentations can extend POC and value-area levels from the period end to the first later touch.
The shared query resolves all requested levels in one ordered source sweep. Candle and tape
corrections invalidate the bound series layer, and removing a candle dependency releases its
presentation handles. Presentation handles reserve at most 32,768 profile rows in total, using the
full 2,048-row tape ceiling for each tape period even when the current tape has fewer levels. Optional
tape and candle developing paths sample at most 2,048 POC/value-area points across a presentation
and lower them as shared polylines. The indicators crate accumulates candle OHLCV on the period's
final fixed price grid; this keeps historical levels comparable as the candle range grows, and
remains an OHLCV approximation. Period queries retain detailed developing history within their own
aggregate limit; ordinary frame construction omits that history when the paths are hidden.

Fixed-range profile, anchored profile and anchored VWAP drawing kinds lower their geometry into the
common ordered frame; the browser drawing-kind map uses the same wire IDs as the engine tool
catalog. The engine resolves each drawing's source itself (`profile_drawings.rs`): an explicit
`configure_profile_drawing` binding wins, then the trade tape of an order-flow presentation or
footprint series in the drawing's pane, then the candle volume series the host registered for a
candlestick or bar series with `set_series_volume_source`. Hosts therefore supply only data; a tool
drawn interactively renders as soon as a source exists. Frame refresh keeps one cached snapshot per
live profile drawing, keyed by source, anchor time range, price window, rows and value-area percent,
and recalculates only when that key or the source revision changes; tape rows merge whole ticks to
fit the row count, and candle rows are capped at the candle model's 512. The fixed-range profile is
a box: its two anchors are opposite corners, so it shares the rectangle's eight handles and edge
and corner drags. While `profile_fit_prices` holds (the default), frame refresh snaps the box's top
and bottom anchors to the traded high and low of its time span. Dragging a top or bottom handle
clears it, and the box then limits the profile to trades (or the uniform share of each candle's
range) inside its price window. The box paints and stays hittable before any source exists. Like
a rectangle, profile drawings hit on their spine and box edges only; the histogram and box
interior grab the drawing once it is selected, so an unselected profile never blocks panning. Volume-profile drawings paint a Deepcharts-style dual histogram around a spine at
the first anchor (aggressor or candle-direction delta to the left, total volume to the right with the
value area highlighted), VAH/VAL lines in the drawing stroke, a POC line, optional extension to the
pane edge, and opt-in POC/VAH/VAL price-axis tags. The box edges and spine are neutral hairlines
derived from the chart text color, and every histogram row keeps one thickness with a one-device-pixel
gap whenever its pitch is at least two device pixels, so dense profiles read as separate rows. Rows, value-area percent, width, visibility toggles and
the five palette colors are drawing options validated by the patch path and persisted in the V1
`volume_profile` style block.
Consecutive TPO boundaries with the same host session identity merge into one profile with
continuous period indices; distinct identities split profiles, and gaps between supplied
segments add no synthetic periods. Initial balance counts periods from the first segment.
The TPO is a first-class series kind (`SeriesKind::Tpo`, wire ID 9, `tpo_series.rs`), not an
overlay on candles. Its rows are ordinary OHLC bars, so autoscale, crosshair, legend values,
last-price chrome, hit testing and trading geometry treat it like a candle series; its frame
builder (`frame/tpo_geometry.rs`) draws one profile per host-supplied session
(`set_tpo_sessions`) in place of candle bodies. A series keeps one cached profile per session
against its data generation: a data change reports its first changed row, so a live tip update
rebuilds only the sessions at or after it (normally the forming one), and an unobserved mutation
rebuilds every session once. The whole series shares the query's 100,000-cell bound; a session
past a bound draws nothing. Each profile fits its session's own time span, packed from the
session's left edge with cells at most 14 CSS px wide, so neighbouring sessions never overlap.
Level of detail is chosen per profile from its cell size: letters, then blocks, then one bar per
row (rows sharing a device pixel merged) when cells fall under 3 CSS px or more than 8,192 cells
are visible. Value-area and single-print colors, the POC line and the initial-balance bar are
lowered into the shared ordered frame, so every executor paints the same cells. A TPO series is
also an OHLC price source wherever candles are: candle profile queries, periodic profile
presentations, volume-profile indicators, profile drawings (`set_series_volume_source`) and
volume direction. `tpo_profiles` remains a read-only query over any OHLC series; the former TPO
overlay primitive is removed.
Price and volume corrections invalidate only drawings bound to that series; tape updates and
replay seeks invalidate drawings bound to that stream even when no footprint series is attached.
A stream remains in use while a profile drawing refers to it, so removal cannot leave a live
drawing with a missing tape.

Each pane owns one unified price-scale collection: reserved `left`, `right`, and overlay (`""`)
scales plus at most sixteen host-created named scales. Named IDs are case-sensitive and pane-local;
each visible side scale retains its own options, range, formatter source, autoscale, inversion,
dense plot-outward order, measured width, and gesture state. Layout reserves the sum of visible
strips on each side while keeping every pane and the shared time scale aligned. Axis ticks,
last-value and crosshair labels, primitives, coordinates, and gestures resolve through the exact
owning scale. Width negotiation measures every axis-side row in a live-value cluster, including the
scaled countdown row; the pane-side title chip is fitted to the available pane instead of inflating
the strip. The countdown row exists only while the host has pinned a clock and the market is trading;
a host reports a closed session with `set_bar_countdown_active(false)`, which hides every countdown row
without changing any series' `countdown_visible` preference. The horizontal grid uses only the innermost visible populated scale, preferring the right
side when equal orders meet. Hidden and empty named scales retain state without consuming layout or
receiving labels and input.

Axis chrome is engine-owned and compact: axis-attached text resolves to 11/12 of `layout.fontSize`
(11 CSS px at the 12 px default) with the configured family, countdown text to 10/12 of layout
(10 px), scaling proportionally with larger fonts. The price strip keeps a stable 1 px border slot,
3 px tick, and 4 px padding on each side while the visible border inside that slot uses the canonical
design-system width; the time strip likewise keeps its existing border slot, text, tick, and vertical padding,
tick, and vertical padding, snapped to an even CSS-pixel height (22 px by default). Price tags are
axis text plus 2 px padding above and below (15 px), while the crosshair Y-axis tag alone adds 2 px
per side (19 px); countdown rows are countdown text plus 2 px padding per side (14 px), and time tags
fit the strip height with 6 px horizontal padding per side. Axis-attached price, time, drawing,
alert, and live-value chips share a 1 CSS-pixel corner radius. Tick
density, collision spacing, drag bounds, and crosshair placement derive from the same metrics, and
hosts measure axis strings at the axis size and countdown strings at the countdown size with matching
weight. Font, DPR, formatter, and minimum-dimension changes invalidate measurements, retained labels,
and layout together.

Pane scale geometry is pane-local. Every scale a pane owns is laid out against that pane's own slot
height and carries the pane's top edge as its single explicit transform into chart-content space, so
autoscale, margins, internal height, tick marks, hit testing, and axis gestures resolve inside the
owning pane alone and never against the stacked content height. Resizing one pane therefore cannot
move another pane's range or coordinates. The pane divider is structural rather than plot chrome: its
resting line, hover band, hit test, and drag geometry all describe the same boundary spanning the
full chart width, including every visible left and right price-scale strip. Tick labels reserve their full line-box height plus clearance at internal pane edges even when `entireTextOnly` is disabled; an off-edge label is omitted rather than allowed to paint into its neighbor.

Series pane/scale rebinding is one validated engine mutation. An unknown destination leaves pane,
scale, data, type, style, visibility, streaming state, and handle identity unchanged. Percentage
and indexed geometry uses each series' own first visible value by default; a chart-level comparison
anchor may replace that base for every overlay without copying rows. The same anchor resolution
feeds the bounded engine-owned comparison legend snapshot, so browser and native hosts present
per-symbol values from one canonical time identity.

Hosts send input and data to the engine. The engine returns query results and a prepared `ChartFrame`. Browser and GPUI adapters normalize native events into CSS-logical pointer and wheel samples. Browser, worker, and GPUI pointer and wheel samples feed the engine input controller. The resolver owns pointer membership, the 5 px Manhattan drag threshold, explicit gesture state, fixed starting pinch centroid/distance, cumulative pinch scale, primary-touch continuation/termination, and cancellation; it retains at most two pointers and performs no move-sample allocation. Pinch moves zoom only around the starting centroid and cannot begin after a one-finger move or long press. Hosts still own platform capture, cursor application, event-default policy, and frame/timer scheduling. GPUI reverses its horizontal wheel delta at the adapter so `WheelSample` uses the browser deltaX pan direction and wheel-up positive y on every host. The engine normalizes raw wheel axes once: pixel deltas use the source pixel ratio, DOM line units retain the reference 32 px rule, and page units retain the 120 px convention. GPUI converts its native line units at the adapter so the default three-line notch resolves to the same 100 px browser notch. Browser and offscreen wheel events enter `ChartEngine::input_wheel` through one WASM operation with their raw axes, mode, platform pixel ratio, resolved wheel options, modifiers, and timestamp; the controller owns zoom/pan routing, motion cancellation, hover, and cursor refresh. GPUI feeds the same controller from its adapter. Normalization includes pointer cadence: browsers already coalesce pointer motion to display frames, and a native host must do the same for brush capture — Wayland delivers per-HID-report motion (~1000 Hz, often one axis per event), and feeding every sample to `brush_create_add` records that axis-alternating staircase as stroke knots. The engine input controller therefore retains only the newest captured sample and frame construction applies it (`flush_coalesced_input`, once per prepared frame; pointer-up flushes before commit), so stroke knots sample the drag trajectory at display cadence on every host without host wiring. GPUI may call it before prepaint to learn whether a frame is needed. Horizontal kinetic scroll follows the reference domain exactly: drag samples are the time scale's logical `rightOffset`, while the reference 0.2/7 px-per-ms speed limits and 15 px minimum move are divided by the bar spacing captured when the drag starts. The resulting coast is therefore zoom-invariant instead of being tuned in raw pointer pixels. Browser and offscreen keyboard events enter the engine controller through WASM; Left/Right pan is velocity-owned rather than destination-owned: key-down gives an immediate bounded velocity kick, the engine adds further low-friction kicks at a fixed cadence while the key remains held, and host key-repeat is ignored except when it changes the requested Ctrl/Shift speed. Key-up cancels the kinetic state immediately. A worker key event without an explicit down/up phase is a discrete press. With host-requested reduced motion, each arrow event applies one discrete step and mouse-pan release never coasts. Ctrl/Shift retain the existing 10x strength relationship to plain arrows. The controller exposes undo and redo of the shared chart history (drawings, indicators and host edits); GPUI binds those shortcuts here, and browser and offscreen adapters now route those shortcuts through the same controller. Escape queues a bounded host event so browser crosshair subscribers receive their cursor-left callback after the engine clears hover. Zoom, scroll, kinetic motion, snapping, selection, drawing/trading preview semantics, and rollback belong here.

Browser and worker mouse, pen, and touch samples enter the engine input controller through WASM.
Both adapters use the same touch pinch membership, zoom, cancellation, and primary-finger
continuation. The browser keeps only DOM touch capture and page-scroll direction arbitration;
yielding to page scroll cancels the controller press immediately.
A finger has no hover: a touch tap, pan, or the finger left after a pinch on a financial-time pane
never shows the crosshair (the replay trim cursor still follows the finger, and general panes keep
their touch hover). The controller schedules a stationary pane touch at 400 ms
(`TOUCH_LONG_PRESS_MS`, the platform long-press convention) through its wake deadline. On that
wake it enters crosshair tracking, keeps the crosshair anchored through one-finger motion without
panning, keeps it after the finger lifts, moves it by the travel of a later one-finger drag, and
applies the configured next-tap or touch-end exit rule. Browser and worker hosts schedule this
engine deadline and call `input_tick` when it arrives.
For consumed wheel input, the controller uses the wheel event's position to promote hover and
resolve the cursor; the browser applies that cursor after the event even without pointer motion.
Complete-build network series add node drag and pin, background pan, and wheel or pinch zoom to
the same press arbitration, ahead of the time-scale wheel and pinch policies (see the layout
families above). A running force simulation keeps `input_animating` true, so the browser gesture
layer cancels the active press before it stops input frames on detach.
The hosts supply CSS-logical coordinates, pointer identity and device, and configured interaction
switches; the controller owns capture identity, the 5 px press threshold (`CLICK_SLOP_MANHATTAN`,
which the browser also reads for page-scroll direction arbitration), click recognition, pan,
axis gestures, hover, and cursor priority. A foreign pointer cannot move, release, or cancel the
captured press. Browser and worker touch membership and continuation follow this controller rule.
The controller recognizes a repeated press by native click count or its bounded 500 ms/5 px
history. It commits double-click on a stationary second release; motion instead retains the
gesture, so selecting a drawing anchor and immediately dragging it works on every host.
The browser and worker pointer adapters pack device, modifier, and configured option bits into
one allocation-free WASM argument. After a controller press completes, the browser dispatches
engine trading intents and alert requests to host subscribers. Window modifier events reach the
controller even when the chart canvas lacks keyboard focus. The engine owns trading tooltip dwell
deadlines; the browser schedules a timer for the exposed deadline and calls `input_tick` when it
expires for mouse, pen, and touch input.

The optional browser brushable Area helper installs one engine-owned composition of an ordinary
Area series and its Delta Tooltip. It sends only explicit style overrides through WASM; the
engine retains the selected range, applies its default and overridden brush styles to the frame,
and clears the range on Escape or double-click through the shared input controller. Mouse and
touch comparison gestures (one touch previews, two touches commit a range) run inside the
controller; each change queues one `DeltaTooltipChanged` event per drain, which the browser turns
into its range-listener notification. The helper queries the active range and detaches the
composition without adding host input listeners.
GPUI's input adapter can take `App::reduce_motion()` at prepaint and forward that preference to
the engine's motion policy before advancing input animations. GPUI has no four-way move cursor, so
its adapter maps `ChartCursor::Move` to the open hand (the pointing hand on Windows, where GPUI
draws hand cursors as the arrow).
Hover arbitration is engine-owned (`ChartEngine::resolve_pointer_hover`, read back through
`input_hover`): browser plugin primitives are JS objects, so WASM gathers their best hit as a
`HostPrimitiveHit` (series, z layer, whether it supplied a cursor) and the engine ranks it against
drawings, series, and general-series items with the reference `hitTestPane` order. The controller
decides whether a primitive cursor wins against active presses, chart tools, and built-in objects;
the browser applies the callback's CSS cursor only when the controller selects it, writes the
cursor only when it changes, and repaints after input only while `frame_pending()` reports a
stale prepared frame, so identical hover samples do no frame work.
Input repaints stay synchronous per event: browsers already deliver continuous pointer, touch,
and wheel events at most once per display frame, and a synchronous render keeps layout-derived
queries (pane geometry, coordinate conversion) current for the next event. Worker kinetic scroll
and animated zoom advance on the worker's `requestAnimationFrame` (a 16 ms timer only where
workers lack it), matching the main-thread host; engine wake deadlines such as long-press and
tooltip dwell keep their exact timers.
Volume-profile indicators are native series primitives rather than output series, so the
controller hit-tests their painted rows itself (after drawings, before series). Hovering a row
shows the pointer cursor and reports `volume_profile:{id}` as the hover object; a click selects the
profile (clearing series, drawing, and general selection) and paints selection anchors on its
first and last rows, point of control, and value-area bounds. Escape deselects it and Delete
removes it, exactly like an indicator series.
Indicator outputs select through the shared series hit test, which also tests what a study paints
beyond its output lines. Swing glyphs of annotated studies replay
`build_study_annotations_frame` at the frame's pixel ratios, so their hits and
selection anchors use the painted geometry. Band fills (between a band's upper and lower outputs)
and threshold bands hit as the lowest-priority `Fill` class: any stroke, range, or point under the
pointer wins, and a click inside the fill alone selects the whole indicator group.
Depth profiles are chart-level depth layers selected through the same controller. Their hit test
replays the frame's own device-pixel bars (`for_each_depth_profile_bar`), so a hit lands exactly on
painted pixels. Profile bars paint in pane chrome, so they are tested after drawings and before
volume profiles and series; hovering one shows the pointer and reports `depth_profile:{id}`.
Selecting a profile clears series, drawing, general, and volume-profile selection (and those
selections clear it); Escape and removal of the profile or its stream clear it. The selected
profile paints the shared accent selection discs at its outer and touch bar tips. Hosts read and
set the selection through `selected_depth_profile`/`select_depth_profile`; Delete does not remove
depth profiles because their lifecycle is host-owned. Depth heatmaps are never hovered or
selected: pointer input over them reaches whatever lies beneath and keeps the pane cursor.
Keyboard focus targets exposed by the browser accessibility layer (price axis, time axis, pane
separator, drawing) route through `input_target_key_down` with a `ChartFocusTarget`. Price-axis
targets exist only on panes whose engine-reported horizontal domain is the financial time scale,
and the time-axis target only when at least one such pane exists; general, polar, and layout panes
expose no inert axis controls and default to an "Interactive chart" name. The engine
owns their bindings: price-axis Home/ArrowUp/ArrowDown, time-axis Home/ArrowLeft/ArrowRight,
separator Home/ArrowUp/ArrowDown, and the keyboard drawing edit session (Enter opens or commits,
arrows nudge, Tab cycles anchors, Escape restores the start, Delete removes). A committed
keyboard drawing edit is one undo entry; the browser only announces the outcome.
Chart-wide arrows move the selected, visible, unlocked drawing instead of panning: one bar or at
least one price tick per step, ten with Shift. A held arrow's auto-repeat steps commit as one undo
entry on release, another key, a new press, or focus loss. Without such a drawing Left/Right pan and
Up/Down are left to the host.

Browser, worker, and GPUI hosts route all pointer, wheel, and keyboard input through one engine input controller
(`chart_input.rs`). A host translates platform events into `PointerInput`, `WheelSample`, and
`ChartKey` values and calls `ChartEngine::input_*`; the controller owns the complete interaction
policy: chart-region resolution, press arbitration (live measure, armed drawing tool, the selected
drawing's anchor handles, actionable trading controls, crosshair action chip, drawing drag, delta
tooltip, Shift measure, pan; a static trading line such as a filled position's entry claims no press,
so Shift-measure and pan start on it; an armed tool places on top of order and position lines and suppresses their hover
feedback, and a selected unlocked drawing's handles likewise win hover and cursor over them), the shared 5 px threshold
through the `GestureResolver`, axis and separator drags, kinetic coasting, click-to-select and
text-edit activation, double-click resets, keyboard bindings, wheel routing, hover promotion, the
trading-tooltip dwell and bar replay playback deadlines, and a semantic `ChartCursor`. A price-axis, time-axis, or pane-separator
drag clears hover for its whole duration, so the crosshair never pins to the plot edge while the
pointer works an axis. Motion that arrives with the primary
button already up (a release the host never saw), Escape, and `input_cancel` abandon the open gesture
without committing it, exactly like browser pointer-capture loss. Host-configurable switches live in
`InteractionOptions` (the reference `handleScroll`/`handleScale` family plus Aeris's
`price_axis_wheel_zoom`). Work only a host can perform arrives as a bounded queue of
`ChartInputEvent`s (context menu, click and double-click notification, text-editor opening, created
drawing, removal of a host-owned series, a native indicator the keyboard Delete removed (reported
by its binding id so hosts tracking it stop restoring it), crosshair leave, Delta Tooltip range
change, and bar replay state change). A
double-click ends whatever press it lands in (measure, trading drag, pan, price pan, capture
creation) before applying its reset. Browser and offscreen adapters, and
the GPUI probe, drain host-owned series removals after controller input; the browser also forwards
click, double-click, and crosshair events to subscribers and opens the DOM editor for engine-owned
editing sessions. Hosts keep event
translation, pointer capture, applying the cursor, timer and frame scheduling, menus, clipboard, and
product persistence; they never re-implement routing, cursor priority, or key bindings. A new
interaction is therefore added to the controller once and every native host inherits it.
`CHART_KEY_BINDINGS` is the complete chart-wide keyboard contract: each key with the exact modifier
sets it accepts. A key outside the table (Alt+Left, Ctrl+PageUp, Alt+Enter) is neither processed nor
consumed, and Escape is consumed only when it cancelled transient state, so the host's application
shortcuts receive every other chord. Escape still drops hover and reports the crosshair leaving, so
hosts drain input events and repaint whenever `frame_pending` holds, not only after a consumed key. The GPUI adapter publishes the table as GPUI keystrokes
(`input::chart_keystrokes`) so an application keymap can reject a shortcut that would shadow a chart
key. Typed scale
commands resolve the effective series, propagate price format across a scale, toggle series/axis
chrome, and move every attached series between price axes as one operation; hosts do not walk engine
series to reproduce these transactions. A price format selected for a scale is retained on the pane
scale: price-kind series that later join it (new series, rebuilt footprints, studies, scale or pane
moves, and rebinding to another built-in scale) adopt it, while volume, percent, and custom formats
stay the series' own. `ChartEngine::format_scale_price` is the one formatter for engine-built price
text on a scale (positions, orders, stop prices, executions, alerts, Fibonacci level prices,
price-label drawings, and drawing price and price-change metrics), in the order host
`priceFormatter`, the scale's selected format, host instrument precision on the tick grid, the
scale's formatter source series, then the default. Committed drawing edits advance `drawing_revision`, so hosts
persist on that revision instead of tracking gestures.
The temporary Ctrl/Cmd OHLC magnet affects a Normal-mode crosshair only while a drawing tool is
armed, a drawing is being created, or an existing drawing is being dragged. Free browsing retains
the raw cursor price even if a host has not yet cleared the modifier flag; explicitly configured
Magnet and MagnetOhlc crosshair modes remain independent of this drawing interaction.
Each drawing also carries its own persisted magnet mode, applied by the engine to every anchor
placement, creation preview, and anchor or single-anchor body drag of that drawing: `off` snaps
only while the modifier is held, `strong` always snaps to the nearest rendered OHLC candidate, and
`weak` snaps only when that candidate lies within 10 CSS px of the pointer. The held modifier
upgrades any mode to `strong`. While a drawing is armed, created, or dragged, a Normal-mode
crosshair follows that drawing's effective magnet, so the crosshair and the placed anchor agree.
Hosts select a mode through the creation patch, a per-tool template, or a property patch; they
never run snapping themselves.

Native financial-frame preparation is also one engine operation. A host supplies the viewport and
native glyph measurement callbacks; the engine installs CSS dimensions and DPR, decides whether
layout/axis work is required, performs optional initial fit, negotiates axes, owns maximum-label
policy, and builds the chart frame plus axis primitives. It rebuilds whenever any frame layer was
invalidated (one invalidation clock covers every layer, including hover-promotion assembly order) or
input changed state since the last prepared frame, and relayouts after an input-driven pane resize.
The host retains renderer-cache invalidation and paint scheduling, but neither reproduces the
preparation sequence nor clears frames by hand to force a rebuild.

Linked-chart ingress is source-aware. Local mutations publish into the bounded synchronization queue;
`apply_external_sync_event` applies host-supplied crosshair, financial visible-range, and general
axis viewport state without
echoing it and without draining unrelated local events already awaiting delivery. Hosts coordinate
chart groups and transport events, but they never clear the engine queue to manufacture no-echo
behavior. Financial linked sync is input-driven: pointer hover publishes the crosshair's time and
price (coalesced to the newest undelivered sample) and leaving clears it, and every input handler
that moves the time scale (drag, wheel, pinch, keys, kinetic and keyboard scroll) publishes the
visible time range. Host-set ranges, data loads and applied external events never publish. A
receiving chart marks the bar that holds the linked time (the last bar opening at or before it,
projected into future slots past the newest bar) and clears its crosshair for a time before its
history. Each chart may name its price series with `set_sync_price_key`; the key travels with the
crosshair, and a receiver whose key differs paints only the vertical time line and time label,
without the horizontal line, price label, markers, magnet or alert chip.
General axis events use a numeric or temporal interval, or category endpoint identities,
so linked charts can retain their own data rows and categories between shared endpoints. A target
ignores an axis event when its scale family or required category endpoint is absent. The browser
package exposes the same ingress with a typed source/revision envelope. The engine keeps a bounded
64-source revision ledger and rejects stale or duplicate envelopes before applying them.
General item hover emits an X/Y semantic value with its axis IDs. The receiving chart projects
those values through its own axis domains and pane geometry, locating the target pane by axis ID;
missing categories or out-of-view
values are ignored. The hover event is emitted when the hovered row changes, and pointer leave
emits the shared clear-crosshair event. A synced target runs the same general hover update as a
local pointer, so it shows the same cursor line and active dots. General panes paint no crosshair
rules or axis tags; GPUI hosts release the pointer through `GpuiChartInput::hover_changed` when it
leaves the chart.

General hover follows Recharts' axis tooltip. A pane with a visible index-axis series (line, area,
range area, range bar, error bar, column, horizontal bar, box plot) and no polar series hovers the
nearest index datum or category band anywhere in the plot, not only over a mark; other panes keep
exact item hover. The engine stores that anchor as the hovered row with an axis flag, suppresses the
item hover ring in axis mode, and keeps primary click on the exact hit, so selection still needs a
mark under the pointer. The frame paints the index-axis cursor (the crosshair `vertLine` style, a
horizontal rule for horizontal bars) in its own segment beneath the general marks, a background-ringed
active dot on every line/area series sharing the anchor datum, and a tooltip in the
floating-layer style on one surface tone: a bold date or category heading, then one row per shared item with
its identity color bar, muted title, and right-aligned value, truncated with "+N more" to fit the pane.
The tooltip is the last segment of the unscissored axis layer, after axis chrome and legends, so it
covers axis labels like Recharts' wrapper; transient-free exports (`include_crosshair: false`) omit it.
Placement mirrors Recharts `getTooltipTranslateByAxis`: a 10 px offset from the anchor, flipped
before the plot end, held at the plot start, then clamped to the chart surface. Pointer hover wins;
otherwise accessibility focus on a general row or layout item anchors the tooltip at the focused
category tick (axis mode) or mark, until Escape dismisses it in the input controller or focus
clears. Because the tooltip is ordered-frame text and shapes, Canvas2D,
WebGPU, GPUI, and native executors paint it identically. `generalTooltip.visible` (default `true`,
preserved by `reset_style_to_defaults`) turns off the tooltip only; the cursor follows crosshair
visibility.

`generalLegend.visible` (default `false`) adds an engine-drawn legend at the bottom of a general
pane by default; `position: "top"` reserves the lane above the plot. Inset and center
positions place the same measured entries over the general plot without consuming its layout
height. Outside left/right positions reserve a bounded width beyond the axes; inside left/right
stack the entries over the plot. A custom `{x,y}` position accepts finite CSS-pixel numbers or percentage strings: `x` is measured across the full chart width from its left edge, `y` within the general pane from its top. It anchors the legend's lower-right corner, reserves no plot space, paints in the unscissored axis layer, and ignores `offset`. A bounded nonnegative `offset` provides separation
at the selected edge. Each entry has one rounded series-color pill and title per series,
or per layout series in a layout pane, stably sorted by name in JavaScript string order (Recharts'
default `itemSorter="value"`); the DOM legend applies the same order.
`general_legend.rs` measures entries with the host text metrics. Horizontal positions
center or edge-align up to three wrapped rows capped at 30% of pane height; side
positions stack at most 16 entries in a bounded quarter-width strip, elide long titles,
and fold overflow into "+N more". The cache tracks scene/layout generation, viewport,
pane position and width, and font size. Top and bottom
placement reserve the legend height before axes are measured. Inset placement reads the
plot rectangle without recursively reserving height. Outside side legends paint in the shared
unscissored axis layer after axis chrome; the engine input controller owns their press
arbitration over the axis region. Custom coordinates may cross pane bounds, so
their hits are checked in axis-layer paint order across panes. In-pane legends are emitted as ordered segments after
the plot scissor, so every executor receives the same geometry. Hidden series stay listed
at 0.61 opacity, the lowest that keeps the muted title at WCAG AA 4.5:1 on the light and dark
surfaces; the DOM legend uses the same opacity. The input controller resolves a primary click on an entry before chart hits,
toggles that series' visibility, and reports `GeneralLegendChanged` so browser handles refresh;
hovering an entry shows the pointer cursor. Touch presses use the controller's 44 CSS-pixel
control profile around each entry; the nearest painted entry wins overlapping expanded bounds,
while a painted `+N more` summary stays inert and mouse hits keep their original precision.
Series markers in this legend, the engine tooltip and
the DOM legend/tooltip share one rounded 4 CSS px pill (`series_marker_prim`).

General text and focus contrast is resolved in the frame with the WCAG relative-luminance ratio
(`Color::contrast_ratio`). A data label inside a column, histogram, or horizontal bar uses black or
white, whichever contrasts more with the bar fill composited over the chart surface; labels outside
a mark keep the theme text color. Layout labels (pie, treemap, sunburst, funnel, sankey) choose
their ink the same way against their fill. Pointer hover keeps the translucent 1 px ring, while
selection and keyboard focus draw the opaque 2 px primary ring in separate interaction slots, so a
focused row stays at least 3:1 against the surface beside a selected one. Layout focus draws the
host focus color inside a white band and a black band, so it reaches 3:1 against any adjacent fill.

General horizontal axes reserve a strip derived from the chart text metrics and add a
separate row for an axis title. Layout and frame construction use that same strip,
so a font or title update moves the plot and its marks together.
General Y axes size their strip from the widest measured tick label plus the axis chrome, falling
back to the financial default text width only before any label has been measured, so short labels
do not leave an empty gutter between the axis and the pane edge.

Secondary clicks use the engine-owned Chart Context query. It resolves chart-space coordinates,
pane, time, logical index, hit series, and price on that series' exact scale (or the pane's canonical
default scale on empty space) without running primary-click selection or activation. Browser and
native hosts may use the payload to build menus, clipboard actions, or order UI, but those side
effects remain outside the engine.

Chart-wide value snapshots are assembled once by the engine from canonical plots, current series kind, pane/scale placement, and each series formatter. Exact logical mode retains every live series and leaves gaps or whitespace null; latest mode independently selects each series' own last non-whitespace logical index and time. The snapshot also carries the previous same-series non-whitespace close/value. WASM only serializes this bounded result, while the TypeScript package maps opaque series IDs to existing handles. Crosshair compatibility `series_data` is filtered from the same snapshot, and crosshair leave exposes a rich latest snapshot while retaining an empty compatibility map.

Sparse host fundamentals use the existing general-series contract: temporal release rows remain sparse, `GeneralInterpolation::Step` lowers to `LineType::WithSteps` (step-after at the release timestamp), and `GeneralSeriesKind::Column` provides the independent-pane histogram form. Row labels are host-supplied as-of release text; the engine neither fetches nor interprets fundamentals, and no value is projected before its release row. The same timestamp/label rows are retained through history gaps and resampling, so replay can mask future releases without a second fundamental-data model.

All interaction hit tests use an engine `HitProfile`. Mouse and pen retain precision tolerances; touch expands semantic anchors and actionable trading controls to an effective 44 CSS-pixel target without changing visual geometry. Cancellation from pointer cancellation/capture loss, host focus or visibility loss, resize, backend loss, or disposal closes scale/scroll sessions without inertia and restores drawing/trading previews rather than committing them.

Built-in frame geometry and series hit testing share one viewport-density query. Resolvable spacing uses the raw rows unchanged. Below one physical pixel per row, the query chooses the deepest summary level whose group fits the average pixel density, uses aligned summary nodes for pixel-bucket interiors, and refines partial boundaries through lower levels or raw rows. The existing per-kind conflation then preserves chronological line endpoints and close extrema, candle first-open/high/low/last-close semantics, and histogram greatest absolute value. The resulting ordered `ChartFrame` remains the only backend contract. Crosshair and trading data lookup remain exact raw/cached canonical queries rather than LOD approximations. Heikin Ashi candlesticks use an engine presentation cache over canonical OHLC that is time-preserving (derived rows keep the source row keys) and keyed by the data generation plus the first-changed row every engine mutation reports: a live append or tip replacement recomputes only the rows from that point, while a mutation the cache could not observe rebuilds it wholesale. Frame geometry, autoscale, and candle chrome may consume the derived values, while `series_data`, crosshair, and trading paths continue to expose raw OHLC. Candlestick body presentation is likewise engine-owned: `set_candle_body` selects `CandleBody::Solid` (the default), `Hollow`, `HollowBullish`, or `HollowBearish` per series. A hollow direction leaves its body unfilled while the body frame and wick carry the direction — an unset border or wick color keeps following the direction's solid body color, and the frame draws even when the host turned borders off — so hosts supply only theme colors through the ordinary appearance channels and never rewrite body colors into hollow sentinels.

The official advanced-series examples are engine-owned feature series, not browser drawing callbacks. Each retains its complete validated payload beside an OHLC-shaped canonical projection used by the shared time/price-scale and query machinery. Grouped bars, heatmap, HLC area, pretty histogram, background shade, stacked area/bars, and whisker boxes construct backend-neutral primitives in the same ordered series layer as built-in geometry. Their official defaults, visible-range rules, pixel snapping, autoscale semantics, and source-data lifecycle are therefore identical in browser and native hosts. Brushable Area is deliberately not an advanced-series data type: it is an ordinary built-in Area series plus transient engine-owned range styling, so data ingestion, retention, LOD, hit testing, price-scale ownership, and all ordinary Area APIs remain on the canonical Area path. The legacy browser input name `brushable_area` is only a compatibility alias and normalizes to `area` immediately. Area-like fills share one design token (`market.area_fill_strong_alpha` → `area_fill_faint_alpha`): an unset Area fill, both unset baseline halves, and the brushable range defaults all derive their gradient from their own stroke color at that strength, strong at the series extreme and faint at its base. Brush default styles are engine-owned (`area_brush_defaults`); hosts send only the fields they override plus each range's positive/negative tone. Native hosts compose the whole interaction with one call, `set_brushable_area(series, Some(options))`: the engine attaches the Delta Tooltip, restyles the area from its active range with those defaults after every gesture, clears the range on pane double-click and Escape, and drops the composition when the series stops being an Area series.

Professional footprint / numbers-bar data has a chart-level tick-truth owner described in
`footprint.md`. `ChartEngine::add_trade_stream` retains one bounded keyed canonical microsecond tape;
footprints, CVD, delta histograms, big-trades indicators and auction markers hold dependent handles, not
provider-event copies. The stream derives integer tick-grid levels, bid/ask/unknown/total volume, POC,
final/session delta, delta percentage, running Max/Min Delta, and diagonal stacked imbalances. CVD
supports session, continuous, and anchored resets and draws as candles (the default) whose open is
the value before the bar and whose high/low are its running intrabar delta extremes, or as a line
through each bar's close; changing the
style converts the same series in place. The delta histogram is a Histogram series marked as a delta
presentation: each column takes its own sign's color (the study's pinned up/down color, else the
painted theme's bullish/bearish token, resolved at frame time so theme switches retokenize it), columns
are equal odd-width bars half the bar spacing wide (`HistogramParams::column_width_ratio`) over a
full-width muted zero line painted beneath them, and its autoscale is symmetric around zero. CVD
and delta are signed traded quantities, so both carry the compact volume price format (K/M/B
suffixes) on their scale, last value and legend instead of falling back to the chart's price
format. Every dependent carries the stream revision
through tip, correction, and retention updates. Stream telemetry attributes retained tape capacity
and dependent rebuild work.
Live tip events update only the active derived bar; a late-event or provider-correction batch is
validated against its final session/bar projection, then merges in place into the canonical tape:
only the tail from the earliest touched canonical position is re-sorted and re-indexed, and the
derived bars reconstruct exactly once from the newest replay checkpoint preceding that position.
Dependents re-project from the first rebuilt bar, so a late print near the tip costs at most one
checkpoint interval of replay instead of the retained tape; big trades replay the raw tape from
their sealed-history start state.
Bars form two tiers. The leading sealed bars are final history whose raw trades were released;
every later bar derives from the retained raw tape and can be rebuilt from it. Stored levels are
per instrument tick, so `ticks_per_row` and the imbalance rules only group and flag rows for display
(`FootprintAggregator::presented_bar`, `ChartEngine::footprint_bars`) and change in place without
replaying a trade or losing sealed history. A late print or correction older than the raw tape would
rewrite final history; it is skipped and counted in `FootprintWorkStats::skipped_sealed_trades`.
Replay inside sealed history reveals whole sealed bars as the clock passes their close.
Each derived bar also carries an engine-owned logical index plus its full-resolution open and close
microsecond times. `FootprintAggregator::bar_sequence` exposes those bounds without collapsing them
to whole-second labels, so several non-time bars in one second and long gaps remain distinct.
Chart-integrated trade-count, volume, and range footprint projections use chart-local row keys plus
an engine-owned sequence sidecar; axis labels, crosshair lookup, and visible ranges resolve against
the sidecar's full-resolution open times, never synthetic UTC timestamps. `BarSequenceMapping`
matches ordered full-resolution bounds and rebases logical anchors across prepend/rebuild operations
without collapsing duplicate second labels. Ordinary candlestick and OHLC-bar presentations bind
to that same chart-level stream and consume the aggregator's canonical OHLC bars; stream-identity
replacement and live batches update footprint, ordinary bars, studies, and big trades together without
copying or reclassifying the tape. Bound ordinary bars reject independent retention caps because all
presentations in a non-time domain must retain the same logical rows. Non-time tip updates now
replace only the affected suffix (falling back to a full projection when retention can shift the
prefix), and derived delta studies and big-trades orders use the same logical row keys. Big-trades
order grouping compares the original microsecond trade times. Big trades (`big_trades.rs`) rebuilds
aggressive orders from the classified tape before filtering them (automatic rolling percentile or
fixed minimum), advances incrementally on tip appends and replays on any other tape change, folds
trades about to be sealed into its replay start state so sealed bars keep their bubbles, and
draws its bounded bubbles as pane chrome above every series of the host price series' pane; value snapshots and series queries resolve their time labels
through the same sidecar. Trading executions, host events, and round-trip geometry resolve their
timestamp anchors through the same index helper. The sidecar is retired when the last live
non-time footprint, candle/bar, or study dependent leaves the chart,
preventing stale sequence labels from affecting later time series.
Auction markers (`auction_markers.rs`) are a separate runtime-only stream dependent capped at 16
handles. Their per-bar marks use per-tick canonical footprint levels rather than grouped display
rows, so changing row size or imbalance rules in place preserves the marks. Late prints and rewritten
tape windows restart auction repair at
`partition_point(start_timestamp_micros <= earliest_changed).saturating_sub(1)` for time bars, or
`partition_point(start_timestamp_micros < earliest_changed).saturating_sub(1)` for non-time
bars (trade-count, volume, range). The strict comparison includes the bar preceding all
equal-timestamp starts because it may also contain a changed print. Each mark depends only
on its own canonical bar, so the suffix needs no earlier neighbour; this remains suffix-only
even when the ordinary bar projection must reinstall after a shrink and avoids replaying the
aggregator's earlier tape checkpoint. Prepending history or evicting front bars refreshes the full
shifted index range; sealing alone leaves marks unchanged. Marks follow stream retention and replay,
and paint visible-only triangles, circles, framed labels and dashed revisitation rays in the same
pane chrome beside big trades. They do not add frame primitives or backend-specific rendering.

Level-two depth uses the parallel chart-side projection boundary documented in `depth.md`.
`ChartEngine::add_depth_stream` owns one keyed, bounded book per host instrument publication. A
validated full snapshot establishes sequence and tick-grid identity; incremental updates are
atomic, and a gap fences all later deltas behind a typed resync request until the host supplies a
new snapshot. The current bid/ask maps, optional per-level order counts, time-bucketed history,
host-detected microstructure events, replay tape, and checkpoints have explicit independent caps.
DOM ladder rows, cumulative curves, imbalance, and time-and-sales are disposable read models over
the canonical depth or classified trade stream, never additional mutable books or tapes.

Liquidity heatmaps retain immutable 32-column RGBA chunks plus one replaceable one-column live
edge. Fixed absolute bucket alignment lets history eviction rebuild only affected edge chunks while
stable image keys preserve executor caches. Each texel is one price tick by one history bucket, and
the frame places it on the chart's own bar slots (`depth_time_slots` in `frame/depth_geometry.rs`):
bar `i` owns the time span from its open to the next bar's open, and a gap wider than 1.5x the
median bar interval (a session break or whitespace) ends the slot after one nominal interval, so
buckets inside the gap are clipped rather than smeared across it. A bucket's horizontal position is
its time interpolated within its bar's slot, so buckets shorter than a bar subdivide it in time and
the live column reaches the latest bar. Contiguous bars of equal slot duration form one piece; each
piece emits one nearest-sampled `Prim::Image` over the chunk's texel sub-rectangle covering exactly
that piece's buckets, vertically spanning half a tick beyond the outer rows
(`DepthHeatmap::price_span`), so cells stay hard-edged at every zoom. The ordered frame emits the
same image contract to Canvas2D, WebGPU, native, and GPUI, followed by ordinary trade/series geometry
and explicitly bound, capped microstructure markers, which use the same slot mapping. Depth profiles ("DOM on chart") read the live book at frame
time and draw one right-anchored bar per row in pane chrome, above series and below price lines,
scaled to the largest drawn row; ticks too short to print a size merge into 1-2-5 multiples with
summed sizes so the book stays readable at any zoom. While a pane carries a depth profile, the
price axis omits every last-value title chip on that pane at frame time (series title settings
are untouched; a heatmap alone keeps them). Depth layers follow their pane through pane swaps and moves, and
become pane-less (drawn and hit nowhere) when their pane is removed. Hosts own provider decoding, recovery, event detection,
tooltips/panels, and the Terminal's authoritative market book; this engine state is a bounded chart
projection of those publications. The typed WASM boundary uses parallel numeric arrays, split
high/low words for exact `u64` sequences, an optional aligned label vector, and decimal strings for
exact sequence/trade identifiers returned to JavaScript.

The chart owns one host-supplied replay clock in microseconds and applies it to every canonical
trade stream, depth projection, and the ordinary time-domain data layer. Source rows and future
events remain retained once while series queries, studies, footprint cells, heatmap buckets,
depth markers, sparse stepped releases, trading
executions, round trips, and host-event geometry expose only the eligible prefix. A host window
crossing the clock is clipped; a wholly future window is omitted. The ordered frame draws one
engine-owned dashed replay cursor in every pane, so Canvas2D, WebGPU, native, and GPUI executors do
not reconstruct replay state. Non-time dependents use their shared sequence projection rather than
interpreting logical row keys as UTC seconds; arbitrary independently timed series are not valid on
that domain.

Bar replay mode (`aeris_charts_engine` `replay.rs`) drives that same clock; it adds no second data
path. Its phases are off, selecting, paused, and playing. Selecting arms the input controller's
`ChartCursor::Trim`: the pane claims every press, an unmoved release trims at the bar under the
pointer, a drag still pans, hover promotion is suspended, and Escape returns to the previous phase.
The crosshair layer then paints only the trim cursor: a 2 px solid vertical line in the theme
primary at the snapped bar, a primary badge with the engine's scissors icon at the pointer, and a
background wash over the bars right of that bar. The horizontal crosshair line and price label are
not drawn, and the time label names the addressed bar on the same primary background. Browsers
hide the platform cursor; GPUI cannot, so its adapter maps the trim cursor to the I-beam. A trim sets the clock to the close of the
chosen bar: one microsecond before the next canonical row, the newest print of a trade-stream time
bar, or the last print that still joins a sequence bar. Steps move between those same boundaries,
reading the canonical timeline behind the clock, so time, trade, volume, range, synthetic, and
resampled bars reveal or hide one whole bar per step; an interval step moves the clock by a fixed
time, revealing intrabar prints. A clock change rebuilds resampled targets from the source rows the
clock leaves visible. Playback runs on the host input clock: `input_wake_deadline_ms` asks for the
next step and `input_tick` takes at most one step per wake, re-anchoring a late or throttled host
instead of bursting, and pausing at the end of retained history. While replay is paused or
playing, Shift+Right/Left step and Shift+Down toggles playback. Every change queues
`ChartInputEvent::ReplayChanged`; hosts render toolbars from `replay_state()` and own no replay
logic. Jump to real time clears the clock; exit restores the clock the host had set before replay
began. The dashed host-clock marker is hidden while the mode is on, because the chart already ends
at the replay clock.

Replay mode lives in one chart, so a host that builds a new chart for the same pane (another
interval or symbol) carries it: `replay_session()` reads the phase, clock, speed, step and the
host clock exit restores, and `resume_replay()` applies them to the new chart. The clock is a
moment in time, so the new chart shows its own bars up to that moment and keeps playing. A clock
before every bar of the new chart pauses with no bar shown and reports
`ReplayResume::BeforeHistory`; rows the host adds later appear up to the clock, and when no older
row can arrive the host calls `replay_select_time` at the clock, which trims at the earliest bar.
Replay availability depends on the chart's rows, not on the bars the clock leaves visible.

Moving the clock forward applies newly revealed canonical events through the ordinary live path.
Backward trade seeks restore the nearest retained aggregation checkpoint, replay only the reported
suffix, and produce the same bars as a fresh load to that clock. Checkpoints are recorded every
1,024 eligible trades and capped at 64 per stream; an older seek starts from the retained tape's
rebuild seed. Depth uses the same 1,024-event interval and 64-checkpoint cap, restores the nearest
book snapshot, and replays only the reported suffix; its ladder, studies, heatmap, and marker
queries all read the replay projection. Retention seals whole oldest bars, releasing the exact
trades they counted without re-aggregating the survivors, and evicts sealed bars from the front:
surviving checkpoints are rebased onto the new tape start and bar positions. Ingest wholly beyond
the clock changes only source truth and performs no dependent work. The existing columnar
`update_typed` path is the bulk ordered bar boundary, while trade batches cross as parallel typed
arrays and update all stream dependents once. The release `perf_gate` advances a shared
footprint/candle chart through 6,000 recorded seconds at 100×, builds every frame, and requires
steady-state retained memory not to grow across complete passes. On the same chart, 600 bar replay
steps, each with a frame build and a toolbar state read, must each fit a 60 Hz frame. It also streams a sustained
order-flow tape across the retention ceiling and injects a late print one bar behind the tip,
requiring the per-update p99, the worst retention crossing, and the late print to fit a 60 Hz frame,
and streams seven sessions of one-minute order flow, requiring every batch through sealing and
session eviction to fit a frame and the stream to keep five sessions within its memory ceiling.
Separate release targets measure four structure/session bindings across one million rows and the
sustained tape with auction markers, without replacing either order-flow history budget.

Renko, Line Break, Kagi, and Point & Figure are engine-owned price-action transforms over one
canonical host OHLC source. Fixed-box Renko requires a two-box reversal and optionally draws wicks
carrying the extremes seen since the prior brick; ATR Renko uses Wilder true range and begins only
after its configured warm-up. Box transforms react to each source close or, under the high/low
source, to the row's high for advances and low for declines with the current direction tested
first. Line Break compares a source close with the high/low of the last configured lines (default
three) and opens a reversal line at the previous line's open so it never overlaps the line it
reverses. Kagi reverses by a configured absolute or percent amount and turns yang (thick) above the
prior shoulder and yin (thin) below the prior waist, splitting the vertical segment at that
reference price. Point & Figure uses fixed boxes and a configured reversal count (default three).
Every transform is one streaming state machine: a full rebuild replays the same per-row step live
updates use, and a checkpoint taken before the newest source row lets a tip replacement restore it
and replay only that row, so live work is bounded by the bars the tip forms. The changed tail
reinstalls in place — data-layer tail truncation, tick-mark tail re-push, and a tail-local sequence
mapping for drawing anchors — instead of rebuilding the axis or history. Source and output are each
capped at 1,000,000 rows/bars and reject overflow atomically. Their output installs through the
same full-resolution bar-sequence sidecar as trade-count/volume/range charts, so replay, labels,
crosshair lookup, drawing rebasing, indicators, and every backend share one logical identity. The
crosshair and value snapshots resolve a derived bar to its source open time, and time-axis labels
come from source rows; several bars formed by one source row share that time and resolve to the
run's first bar. Drawing anchors persist as the bar's (open, close) source times plus its
occurrence among the consecutive bars sharing them, clamping to the run's last bar when a rebuild
shortens the run. A chart permits only one independent non-time source;
derived indicators may share it, but another synthetic transform, arbitrary independently timed
series, or a non-time trade stream must use another chart. Renko and Line Break use canonical candle
or OHLC-bar geometry, Kagi lowers to shared horizontal/vertical line primitives with the thickness
switch at the shoulder/waist price, and Point & Figure
lowers bounded X/O text (with a dense-column line fallback), so executors contain no transform math.
The transform definition (series id plus options) round-trips through chart-state V3
`price_transforms`; the canonical source and the derived projection remain host-owned and are
intentionally excluded from persistence, consistent with every financial series definition and
market-history payload. Reconfiguring a series keeps its canonical source and rebuilds atomically.
The configured tick size owns the series min-move/formatter and the shared autoscale, frame, and hit
paths use complete row bounds (whole `ticks_per_row` rows padded half a tick) on the series' ordinary
pane-local price scale. Any series may carry a `render_before_time` cutoff: rows at or after it keep
their data, scale participation, and last-value chrome but are not drawn. An order-flow
presentation never hides its primary: a host showing a footprint installs the primary as
whitespace (times only), so it supplies the bar grid and time axis while the footprint series owns
autoscale and draws the last-value label, price line, countdown and bid/ask. Which of those show,
and the label's title, still come from the primary (`price_chrome_source`), so the host's
price-axis toggles and symbol title apply unchanged to a footprint chart. A partial live price line (the default extent) runs from the latest bar to the edge where its price scale and last-value label sit, so it follows the scale to the left or right side (`live_price_line_span`); a full line spans the pane. Up/down volume histograms read each
column's direction from the candle or bar series a Volume indicator was computed from, then from
the primary bar and, where that row is whitespace, from the visible footprint bar in the same slot.
A host that presents a footprint can therefore keep its OHLC bars in a hidden candle series as the
Volume source, so every column keeps its direction. Footprint bars the tape does not cover stay
empty rather than falling back to OHLC, and a volume column with no direction source keeps the
series' solid color. Automatic rows (`ticks_per_row == 0`) keep levels at the
instrument tick and merge them per frame in 1-2-5 steps into legible display rows, recomputing
imbalances and POC on the merged rows at the configured text size; unmerged dense rows shrink cell
text to an 8 px floor before dropping to cells. Footprint autoscale caps a stored row at 1.6 font
sizes and reserves the two-line bar summary (delta, volume) printed under each cluster as bottom
margin, so every host inherits the same compact layout (see `docs/footprint.md` §4). A cluster
fills 90% of its bar slot at every zoom. `fit_footprint_viewport`
(TypeScript `footprint_series_api.fit_viewport`) opens the cluster zoom (`FOOTPRINT_BAR_SPACING`)
at the real-time edge and returns every footprint price scale to autoscale. Appended host suffixes accumulate on the
presentation's tape, so footprint bars outlive a host's shorter sliding trade window. Past
`ORDER_FLOW_MAX_RETAINED_TRADES` raw trades the oldest whole bars are sealed (with the shared
retention hysteresis); sealed history keeps at most `ORDER_FLOW_MAX_RETAINED_SESSIONS` sessions and
the stream at most `ORDER_FLOW_MAX_STREAM_BYTES`, evicting the oldest sealed bars from the
footprint, its studies, big trades, and the stream together. `prepend_order_flow_history` joins an
older backfill page in front: into the raw tape while nothing is sealed, otherwise as sealed bars
aggregated on their own, joining a shared boundary time bar exactly and carrying the page's session
delta forward. Once bars were evicted, older pages are refused (`history_full`).
`replace_order_flow_window` installs a host's rewritten bounded window (corrections,
cancellations, backfill, a restarted tape) as authoritative only from its earliest print onward,
so bars older than the window, sealed history included, are kept.
`reconfigure_order_flow_presentation` changes rows, imbalance rules, cell display, the shown
footprint, CVD and delta series, and the big-trades indicator in place on the same stream, so a
host never rebuilds history for a settings or chart-type change; only a different tick size or bar
aggregation needs a new presentation.
Footprint bars ultimately emit the same ordered `ChartFrame` as every other series, and no backend
may infer order flow from OHLC or recalculate footprint math.

The upstream heatmap-around-line and background-shade examples are compositions: the specialized engine series is ordered beneath an ordinary line series rather than duplicating that base-series geometry. Heatmap `cell_shader` callbacks are the one styling boundary in this group; the browser evaluates the callback while normalizing input, and Rust retains the resolved color with each bounded cell so every renderer executes the same prepared frame.

Trading is a first-party engine domain, not a drawing, series, primitive, or plugin. Each chart owns host-supplied typed position, order, group, and execution identities; broker relationships and instrument metadata; semantic trading style; dedicated hit state; and a bounded intent queue. The host remains authoritative for broker state. Pointer movement changes only a chart-local snapped preview. Release emits one broker-neutral typed intent directly, and the chart offers no inline confirmation step of its own: a host that gates modifications runs its own confirmation around the intent before answering it, which keeps that policy where the host's instant-order-placement setting already lives. The chart also APPLIES the change as it emits — a closed order or position leaves the chart, a dragged line stays where it was dropped — and keeps only a rollback, so rejecting the intent restores the object exactly as it was. Nothing is parked in a pending tint waiting on an answer, because closing means the object is gone and moving means it has moved. Confirmed objects change only through a subsequent host snapshot or incremental update. Accepted previews remain visibly dotted and pending until that authoritative update arrives; rejected or discarded previews disappear without mutating the confirmed object. Trading state, previews, intents, and executions are runtime-only and never enter drawing persistence.

The trading contract is explicitly multi-account and host-authoritative: every runtime object may carry a bounded validated account ID, and one engine-owned visible-account filter gates both rendering and hit-testing without removing hidden objects from the snapshot. Host annotations on positions and orders are capped, validated atomically, and rendered as shared chip geometry with deterministic overflow; their tone and tooltip are presentation metadata only. Trailing and break-even trigger lines use host-supplied prices, while price-bearing intents also carry an exact integer tick index when instrument tick metadata permits it. Execution markers resolve each fill to the bar that contains its time (the last bar opening at or before it, shared with host events and the comparison anchor), and every visible fill of one side on one bar shares one mark placed outside what the scale's primary series (`primary_series_on_price_scale`) paints there, so overlays on the same scale such as host studies or compare lines never displace it: buys below the bar's rendered low, sells above its rendered high, using the Heikin-Ashi wick when shown, the column top for histograms, and for line, area, and baseline series the stroked line across the mark's full width (its slope toward each neighbor, or a stepped line's riser, padded by half the line width), so a mark never floats off the series or touches its line. One engine layout (`trading_execution_layout`, bounded to visible bars) feeds both the frame and hit testing; hovering or pressing a mark draws a tick at every fill's exact price on the bar, a dotted lead, and a fill tooltip on the mark's outer side. The default mark is an open `Polyline` stroke in its own themable `execution_buy`/`execution_sell` colors, kept apart from the order chrome: one fill draws a shaft with one chevron, and each further fill on one side of one bar stacks one identical tailless chevron nearer the bar (at most five), so the mark counts the fills, only the outermost (newest) chevron keeps the shaft, and the hit box and outward placement follow that height. Hovering over a mark answers with the pointer cursor. Exact-fill ticks mark the true fill price on every series type, even where a line-type series draws nothing at that price. Marks also accept circle/triangle and quantity sizing. Bounded host round trips add outcome-colored connectors and labels. Host event markers and risk windows use a separate transient overlay layer with bounded IDs, deterministic pixel-column LOD collapse, and dedicated host hit results; they never enter drawings, undo history, or persistence. Linked charts use semantic crosshair and visible-time-range events carrying source and monotonic revision; external application resolves values against local data without re-emitting, preventing echo loops.

Price alerts use the same host-authoritative boundary. The engine retains at most 4,096 typed alert-line indicators and paints them through the canonical pane/axis frame; it does not evaluate conditions, persist alerts, enforce account limits, run background timers, or deliver notifications. An alert line's price tag always shows its formatted price, exactly like every other axis tag; an optional host label remains metadata and never replaces that price. What names the line visually at rest is a badge chip attached to the tag's pane-facing edge (left or right according to the alert's price scale), carrying a bell drawn from prims rather than a font glyph, rounded on its outer edge and square against the tag so the pair reads as one control. Hovering an alert line (or tapping it on touch devices, where there is no hover) reveals an engine-owned pill box on the price-scale side of the line on the chart surface with a 1px theme border, carrying its title (the host label or a formatted condition/price summary, truncated to fit narrow mobile viewports) with `trading_control_rect` optical vertical centering, a 1px vertical divider, an integrated close cell using `push_trading_close_icon`, and an endpoint dot; crosshair lines are suppressed while the pointer hovers an alert so they never cut through the chip. Activating the remove button (or pressing Delete/Backspace while an alert is selected) removes the alert line immediately and queues a bounded `AlertRemoveRequest` for host subscribers (`alerts().subscribe_remove_requests`), mirroring the trading cancel boundary. Active alert chrome derives from the theme-aware muted-text token rather than the primary blue accent; triggered and expired states retain warning and darker-neutral colors. The crosshair price label exposes one engine-rendered multipurpose action chip on its primary price scale: an attached button, rounded on its outer edge and square against the tag with no radius on the tag side, carrying the original circular-plus SVG from `packages/charts/src/assets/icons/add.svg`. Its alpha masks for integer sizes 1 through 96 are generated by the pinned browser rasterizer (`node examples/web_demo/build_crosshair_icon.mjs`, with `--check` for verification) and embedded in `aeris_charts_render` as a bounded run-length asset. Each engine retains only the current size as immutable RGBA pixels; an axis frame shares those pixels and the shared converter emits an integer-aligned image primitive for every backend, including workers. Font/DPR changes select the matching mask; device recovery reuses the retained image. No runtime SVG parser or renderer-specific icon shape is involved. The chip stays visible whenever the crosshair is (excluding the touch drawing reticle); hovering it lifts the fill a step with no blue fill. Activating that exact hit zone (including via touch during dormant touch-tracking crosshair inspection) emits a bounded chart-level action request carrying pane, scale, and price; the browser package forwards it to host subscribers so the host can offer alert, limit-order, horizontal-line, or other context-appropriate actions. The request does not choose an action or carry alert defaults. Alert metadata represents the regular-price `crossing`, directional crossing, greater/less operators and the `only_once`/`every_time` frequencies, plus interval-dependent per-bar, bar-close, and per-minute frequencies. These values are display/configuration metadata only until the host returns an authoritative line snapshot or update. Alert lines and pending action requests are runtime-only and never enter chart persistence.

Official primitives with chart semantics are likewise retained by the engine. Series primitives follow the source across panes and own their bounded data, hit state, autoscale contribution, and pane/axis views; pane-only primitives retain a stable `PaneId`. Delta Tooltip is a non-candlestick interaction: the engine rejects attachment to candlestick series and removes an attached Delta Tooltip if a convertible built-in series later becomes candlesticks, while the ordinary Tooltip remains available for candle inspection. The ordinary Tooltip snapshot is a structured bar inspector rather than a one-value DOM guess: Rust resolves the exact hovered source row and returns its retained Open/High/Low/Close for candlestick, bar, area, line, baseline, histogram, and other ordinary presentations. Scalar host rows already normalize the same value through all four canonical columns, so scalar area/line data has coherent OHLC while an area/line presentation over retained OHLC can inspect the complete bar even though it paints Close. Optional volume is explicitly host-associated through a timestamp-aligned `volume_series`; the engine never guesses which independent histogram means volume. Tooltip chrome reads the chart's resolved surface, foreground, muted text, border, and font at the browser boundary so light/dark theme changes cannot drift from the chart. Brushable Area composes an ordinary Area series with Delta Tooltip and transient `SeriesEntry.area_brush` presentation state. While that helper is attached, primary mouse/pen pane-drag belongs to the comparison gesture instead of starting a competing canvas pan; price/time-axis drags and manual scale unlocks remain the ordinary Area behavior, and the helper never globally changes `handle_scroll`, `handle_scale`, or chart crosshair options. One-finger touch can still pan normally, while the Delta Tooltip's existing two-point touch interaction remains available. Delta Tooltip owns its own comparison guides, and clearing/detaching the interaction simply drops the transient brush state so the untouched Area renderer is restored. Setting or clearing brush state invalidates only that series' retained geometry; it does not advance the series-store revision, so a drag step never rebuilds layout, autoscale, grid, axes, drawings, overlays, or other series. A browser may decode an image or evaluate a user-supplied color/format callback at the platform boundary, but it sends the bounded result back to Rust. The engine stores image watermarks as RGBA8 `RasterImage` values and emits one shared `Image` primitive; Canvas2D, WebGPU, GPUI, and native executors only upload/cache and paint that prepared image. The image contract snaps each destination edge to a device pixel, quantizes opacity to the nearest 8-bit alpha value in every executor, skips images whose quantized opacity is zero, and requests the primitive's sampling (bilinear by default, nearest for hard-edged cells such as depth heatmaps); ordinary text keeps its separate nearest/rotated sampling rules. Canvas2D requests low-quality smoothing for bilinear images and disables smoothing for nearest ones because the HTML standard leaves the exact smoothing algorithm to the browser. WebGPU clamps its image-atlas sampling to the image slot and uploads premultiplied colors. GPUI pads its cached image with repeated edge pixels to prevent its fixed sprite sampler from reading neighboring tiles. GPUI keys that cache by quantized alpha byte and nearest replication factor; the scaled-image pixel gate allows at most one channel value of sampling or alpha rounding difference.

An indicator binding keeps its public definition, compact private runtime, and ordinary canonical output series separate. Sparse runtime checkpoints are tied to source row positions and to the source and optional volume-series generations. A tail mutation advances only bindings that depend on that source and installs only changed output rows; a historical mutation resumes from the nearest valid checkpoint and replaces the affected output suffix, while truncation or complete replacement performs a clean rebuild. Removed source/output series drop the binding and its runtime state together. VWAP bands use the same sparse checkpoint boundary for weighted basis, population deviation, and percentage bands, with an engine-owned session/weekly/monthly reset key.

Indicator output metadata is additive and binding-complete: the first output's monotonic series identity is the stable binding identity; every output reports the full structured parameters, source and optional VWAP/VWMA volume source, stable output name, index, and count. Native hosts may also enumerate one typed definition per live binding in deterministic creation/dependency order and recreate it through the generic `IndicatorKind` entry point, remapping source, volume-source, and ordered output identities as they go. This definition snapshot excludes runtime calculation state. Scalar series can also carry renderer-neutral semantic presentation owned by the engine: fixed threshold regions lower into the canonical translucent oscillator channel plus dotted boundary lines, and momentum histograms reuse the canonical four-state market palette while treating whitespace as a reset. Hosts declare those semantics but never receive or retain render primitives or palette logic. The host groups and renders legends from binding metadata; indicator values still come through the ordinary chart value snapshot. Study bindings additionally carry a typed scalar input (`open`, `high`, `low`, `close`, `hl2`, `hlc3`, `ohlc4`, or `hlcc4`) selected at the engine boundary; aggregate inputs never become duplicate canonical series storage. Instead the binding keeps the aggregate column, and any volume column aligned to source timestamps, as runtime input state counted in indicator memory telemetry; each update rewrites both from the first changed source row only. Multi-input bindings align VWAP and VWMA volume inputs by exact timestamp rather than row position, using the documented unit-weight fallback for missing timestamps. A change to a volume series on its own timeline is mapped by timestamp to the first source row whose aligned volume can differ, so a live volume append rebuilds only the tip. Each output also exposes a compact engine-owned style snapshot (visibility, line, marker, area, and directional colors) and accepts an atomic validated style replacement, so per-output styling survives host persistence without kind-specific reconstruction. WASM hosts can query the same bounded parameter/output schema by indicator kind, so property panels do not duplicate engine definitions.

Chart-local custom studies use the same indicator binding, aligned scalar output, chaining, style, legend and value paths as built-in studies, but their computations run through a non-cloneable `CustomStudyRuntime` supplied by a registered factory. This differs from external studies, where the host pushes already-computed values. A binding's runtime is either built-in incremental state or custom state; engine-owned scheduling passes a tail update only after contiguous successful coverage, otherwise the changed suffix or a full rebuild. Registration accepts at most 64 typed definitions with 1–5 outputs each, and a chart owns at most 32 custom bindings. Parameter descriptors and output lengths/numbers are validated at the engine boundary; NaN represents whitespace. The engine omits each built-in and custom output's leading whitespace and warm-up rows independently from its aligned time range, retains interior whitespace rows, and leaves wholly blank outputs empty. A correction at or before an existing output's first row replaces its entire aligned range so a moved warm-up boundary cannot leave stale rows. Thus chained studies never consume leading or faulted blanks as numeric prices. A failed callback or invalid output faults that binding, clears every output, rebuilds dependents, queues one of at most 64 retained fault events and awaits explicit retry or a source/parameter change. Per-binding call and row counts expose work without imposing a nondeterministic wall-clock deadline. Custom bindings persist their type, exact version, normalized parameters, output count and dedicated-pane placement with V3 definitions and styles, not their runtime. On import an unregistered or version-mismatched implementation remains pending with aligned whitespace outputs on their restored panes; its pane placement consumes the restore cursor, leaving later studies in place. Matching registration applies plots and output titles while retaining restored styles and panes, then rebuilds the binding and dependents. Pending and previously faulted source updates write only the changed whitespace suffix; a newly faulted binding first clears its formerly valid values. Marker-plot output values use the shared study-marker geometry helper at their exact prices instead of a new frame primitive. The engine and rendering crates retain no browser or GPUI dependency. The main-thread WASM adapter runs `init`/`update`/`rebuild` synchronously, preserves capacity-doubling typed-array mirrors while copying only changed input suffixes, and copies the callback's suffix outputs back into the engine. The TypeScript chart guards callback re-entry with a typed error and delivers queued faults after every guarded WASM path that can compute studies, including ring drains and series pops; offscreen worker charts reject custom-study registration and binding.

Structure-study foundations use schema revision 2: `Choice` descriptors retain ordered options and defaults; ordinary descriptors omit options. The engine accepts an optional runtime-only, host-supplied UTC study calendar of at most 20,000 ordered, disjoint spans. Adjacent spans sharing a session identity merge; uncovered rows have no host session. UTC day, Monday-start week, and month spans require no host timezone. Replacing a calendar rebuilds bindings that opt into host sessions and their dependent indicators, without persisting calendar data. Session high/low develop per UTC day or host session; previous day/week/month levels become available only on the first row of the following period, with a host session's trading day determined by the UTC date of its last included second. Opening-range high, low and midpoint develop for the configured number of seconds from the session start, then freeze until its end. The indicators crate retains sparse session-state checkpoints every 1,024 rows so tip updates process one row and historical repairs replay only the affected suffix plus one checkpoint interval. The indicators crate owns confirmation-ordered swing markers, bounded by retained source rows rather than a global event count: swing points emit at most two markers per confirmation row. A source retention trim rebuilds structure bindings cleanly from retained rows, so no annotation retains context from dropped rows. Scanner state is checkpointed every 1,024 rows; corrections replay no more than the suffix plus one checkpoint interval and bounded pivot lookback, never the full history as an eviction fallback. The marker interval tree clears only truncated leaves during a repair, updates their affected ancestors, and reuses its allocation; tip repairs do not rebuild indexes across retained history. Annotation capacity is included in indicator memory telemetry. Bindings retain those annotations apart from their ordinary output series. All four structure/session studies place their outputs on the source pane and scale. Swing points are a typed engine binding whose swing levels are aligned stepped scalar series. Time-only rows still occupy merged time points but do not anchor the base index unless their series explicitly sets `rows_count_as_data`. Otherwise the base index is the last non-whitespace row across live series, or zero when all rows are whitespace. The binding owns a pure OHLC scanner, derives annotations during source rebuild and propagates aligned output changes to chained indicators; it consumes complete OHLC candles and therefore rejects scalar input overrides. Only definitions and output styles are persisted; annotations are rebuilt from source data. The shared frame emits swing markers in the owning output layer using existing primitives, querying interval-indexed visible annotations instead of scanning retained history. Rust and browser hosts can query a typed annotation snapshot by binding identity. The engine does not ship an EMA ribbon or the market-structure, fair-value-gap, and order-block studies; a host composes several EMA bindings instead.

The curated built-in study suite (32 built-in `IndicatorKind` variants across Moving Averages, Trend & Cloud, Volatility & Channels, Momentum & Oscillators, Volume & VWAP, and Sessions & Levels, plus `Custom`) shares one binding, schema, persistence, and checkpoint/bounded-window repair path. Volume defaults to its own dedicated pane (histogram + moving average) rather than overlaying the price pane. Relative Volume renders as a zero-based histogram with a 1.0 dashed guide and three-tier highlight coloring (muted below 1.0, bullish at 1.0–1.5, amber surge at 1.5+), dividing current non-negative volume by the mean of the previous configured bars while keeping zero baselines as gaps. SuperTrend renders with directional bullish/bearish per-point colors and `LineBreakMode::OnColorChange` disjoint trend segments; Parabolic SAR renders as bullish/bearish dots without connecting strokes; Ichimoku Cloud displaces Leading Span A/B +26 bars forward with a crossover-split Kumo cloud and Lagging Span -26 bars backward; CMF renders as a zero-anchored baseline series with green/red gradient fills; Squeeze Momentum (TTM Squeeze) renders a four-state momentum histogram paired with zero-line squeeze-state crosses in its own pane; TWAP resets equal-weighted HLC3 per session/week/month with clean reset breaks; ADR Levels project prior-N-day rolling range highs/lows with collision-avoided right-edge level tags; and VWAP/VWAP Bands break cleanly across reset boundaries. Customizable trading sessions / killzones (`SessionZonesConfig` + `SessionZoneDefinition`, capped at 16 zones) evaluate editable `HH:MM` schedules (including overnight wrap) in any valid IANA time zone via `aeris_charts_core::time_zone::IanaTimeZone`, emitting shaded underlay bands, optional session High/Low range boxes, and top labels into the shared frame and persisting in V3 state. Multi-Timeframe (MTF) indicator bindings (`add_mtf_indicator`, optional `mtf_interval_seconds` on bindings and V3 state) resample source OHLCV into UTC-aligned higher-timeframe buckets, evaluate the requested built-in indicator on those buckets, and project strictly completed higher-timeframe values (`htf_bucket_end <= ltf_time`) onto the lower-timeframe timeline as non-repainting stepped lines (`LineType::WithSteps`) with zero lookahead. Shared engine presentation foundations handle semantic theme-aware multi-output palettes and moving-average palette cycling (preserving explicit user overrides and `reset_style_to_defaults`), generalized `BandFillSpec` uniform and directional crossover-split cloud fills (`Prim::BandFill`), dots/crosses marker plotting and `LineBreakMode::OnColorChange` directional breaks, incremental session/period `segment_break_times` with collision-avoided right-edge level tags, horizontal `bar_offset` displacement across frame construction/hit-testing/autoscale, and bounded inline `SeriesReferenceLine` oscillator guides — all lowered into existing backend-neutral frame primitives so GPUI, WebGPU, Canvas2D, and tiny-skia stay in parity. Retired legacy built-in kinds remain listed in `persistence.rs` (`RETIRED_INDICATOR_KINDS`) so saved V3 layouts drop retired studies and their dependents cleanly during import without failing restoration. The WASM schema query resolves canonical definitions through the engine rather than duplicating parameter defaults in the browser adapter.

Drawing anchors, kinds, styles, pane association, stable z-order, and metadata remain the only authoritative committed drawing state (temporary hover/selection/drag/edit promotion never rewrites it). Built-in tool semantics are described by one compile-time engine catalog: stable wire/name identity, placement class, point-count rule, handle policy, movement-axis restriction, straighten behavior, semantic bounds extent, defaults, and platform-edit requests. Trend-line labels resolve their 3×3 left/center/right and top/middle/bottom positions against the actual segment rather than its bounding box; an inline middle label splits the shared stroke around its measured text extent so no backend paints through the glyphs. A rectangle's optional middle line (off by default, with its own visibility, color, width, and style) splits the same way around a middle-aligned rectangle label. The catalog includes Long Position and Short Position as single-click preset tools whose committed semantic points are entry, target/width, and stop. Target and stop are normalized to opposite sides of entry, stop shares the origin edge, and editing uses four dedicated controls (target, entry/origin, width, stop) rather than generic anchor behavior. Their one-click presets open asymmetrically at 2:1 reward/risk, with fill-only entry→target profit and entry→stop loss zones, a thin neutral-gray center entry line, target/stop statistic labels and a central P&L/Qty and risk/reward summary while the position is selected, and filled neutral/green/red owning-scale Y-axis price tags. Position run progress is a derived three-state model bounded by the position's horizontal lifetime. Pending positions emit no progress until the first post-placement candle reaches or crosses entry; that candle becomes the progress origin at the exact entry price. While filled and active, the endpoint is the latest in-box candle's Close/current value, so the active reward/risk side follows current position state rather than a historical or current wick extreme. The first candle after fill to touch target or stop completes the run: target-first freezes at the exact target price and stop-first at the exact stop price; a same-candle target+stop touch is conservatively stop-first because OHLC cannot determine intrabar ordering. The stronger opacity covers only the traveled x/y rectangle from first-fill entry to current/terminal price, never the whole TP/SL zone or untouched empty area, and neither overlay nor connector projects beyond the position rectangle. Reward and risk use the same explicit progress-emphasis opacity, stronger than the untouched base-zone opacity, so an SL run is emphasized exactly like a TP run rather than depending on subtle repeated alpha compositing. The connector remains dashed neutral gray. LOD extrema summaries plus prefix binary search keep entry-cross and first-boundary discovery bounded for long-lived positions; an OHLC gap across entry is deterministically treated as a cross and drawn at the semantic entry level because no exact intrabar path is available. The run overlay is rebuilt with pane chrome so series updates do not rebuild retained drawing geometry, but it is emitted immediately after its own drawing part (and shares that drawing's retained segment, whose revision covers both caches), so an idle position keeps its drawing z-order instead of painting above every other drawing. The selected position's statistic labels are emitted in chrome after it so the dashed trend never paints over their text. The catalog is not a runtime plugin registry; adding a built-in tool extends this deterministic engine-owned definition rather than teaching each host or renderer how the tool behaves. One chart-local `DrawingController` owns the armed tool/template plus pending anchored placement, captured freehand state, and the transient Shift-click measure. Browser and GPUI hosts forward generic press/move/release/activation/finish/cancel actions and retain only platform duties such as pointer capture, event coalescing, editor surfaces, and repaint scheduling; hosts do not branch on concrete drawing kinds to decide creation behavior. Ctrl/⌘ + drag on an unlocked drawing's body duplicates it inside the same controller: `drawing_duplicate_drag_start_at` places an unrecorded exact copy on top, selects it, and drags it with the ordinary drag session (the held modifier does not act as a magnet override); a moved release records one `Create` history entry and emits `DrawingCreated`, while a release inside the click slop or a cancelled gesture removes the copy, so hosts only forward pointer modifiers. Ctrl/⌘ + drag that starts on empty pane space (not touch) opens an engine-owned selection box (`PressMode::DrawingMarquee`) clamped to the starting pane and painted in that pane's overlay; release selects every drawing whose canonical frame primitives touch the box (`drawings_touching_box` re-emits each candidate's drawing, text, and label prims and tests them, so a box inside an unfilled outline misses it), a box touching nothing clears the selection, and a click without movement stays an ordinary click. The selection is one sorted set plus a primary id: every member paints its handles and is hit-testable by them, and group operations (remove, schema-filtered options patch, lock, visibility, clone, and a multi-drawing options edit session) each record one `DrawingCommand::Batch` history entry whose undo restores removed drawings selected.

A chart-local derived runtime maps the existing monotonic `DrawingId` values to conservative logical/price bounds, coordinate-keyed media-space anchor geometry, and pane-local z-ordered candidate lists. Candidate queries first reject drawings in semantic space, then test cached conservative screen bounds; only viewport or pointer candidates rebuild coordinate geometry and reach canonical primitive emission or precise hit testing. Tool anchors resolve into one backend-neutral drawing-geometry vocabulary before either body hit-testing or `Prim` emission, so the interactive body and the rendered body share the same segment/ray/full-line/rectangle/polyline geometry and terminal decorations. Frame construction alone lowers that resolved geometry into the shared render IR; Canvas2D, WebGPU, GPUI, and native/headless executors never receive a drawing kind and cannot fork tool semantics. Full-span horizontal lines, full-height vertical lines, and half-infinite horizontal rays retain explicit unbounded dimensions rather than fake finite extents. The multi-click Path stores two to 100,000 vertices, emits one straight polyline with an open terminal chevron, exposes every vertex for editing, treats the two arrowhead wings as body-movement targets, and commits one history command only when double-click or Enter finishes it; Backspace removes the latest pending vertex and Escape discards the pending path. Brush remains a press-drag freehand placement class: its bounds are computed once on semantic mutation, padded for curved interpolation, and remain conservatively unbounded during an active capture before one exact pointer-up rebuild. Capture decimates pointer samples by distance and leaves the frame untouched when a sample is rejected, so rapid input invalidates the drawings layer only per accepted point. Runtime bounds, resolved geometry, controller state, counters, and index entries are never serialized.

Selection handles are owned by the same resolved geometry. Every drawing handle paints as one pixel-aligned bordered shape (`push_handle`: a 12 px round or square with a solid 2 px primary ring, rounded to whole device pixels with a 1 px minimum, inside a theme-derived fill; series and study selection anchors use the same 2 px ring around a 3 px disc), so ring thickness is identical on every tool and backend; rectangle and ellipse edge midpoints and position controls are square, signpost tops are square, and the rest are round. `anchor_handle_points` (drawings/geometry.rs) places each semantic anchor's handle on the stroke it controls: a regression window's anchors on the fitted center line, a parallel or flat channel's width anchor on the opposite boundary's midpoint, a Fibonacci channel's on level 1, a rotated rectangle's depth anchor on the far edge, and a fixed Gann square's free corner on the grid end. `ChartEngine::drawing_anchor_handles` is the single caller for both selection-chrome painting and anchor hit testing, so a handle is grabbable exactly where it is drawn; the generic anchor drag applies the pointer delta to the semantic anchor, which moves the projected handle with its stroke. Anchors that define a body without lying on it are tied to it by construction guides resolved with the body: the trend legs of Fibonacci extension and trend time (dashed) and the pitchfork family's tine base plus, for the shifted-origin variants, a dashed leg to the median origin. Guides are emitted as polylines in the drawing's own segment and hit-test as part of the body.

Creation previews every placement stage. Once all anchors are known (placed anchors plus the cursor), the pending drawing renders through the full resolved geometry; before that, a multi-anchor tool paints its legs so far as one polyline in its own stroke (the bars pattern shows its source window as a dashed outline), with handles on the placed anchors, so the shape builds live click by click. Curved bodies (circles, ellipses, arcs, Bezier curves, Fibonacci arcs, circles, wedges and spirals, and Gann quarter arcs) tessellate adaptively in device px: `arc_segments` sizes chords so the worst chord stays within 0.1 px of the true curve (curves bound it from their control-polygon bend), between 8 and 2,048 chords per curve. Fill edges and level bands reuse the stroke's sampling so fills sit exactly under the outline, and precise hit testing uses the same chord rule.

The line catalog also includes directed rays, extended lines, info and angle lines, cross lines, and arrow lines. Ray bounds retain the direction from the first anchor for viewport culling; the shared resolver projects rays and extended lines to the pane edge. Cross lines resolve one anchor into full horizontal and vertical arms. Arrow caps (the Path tool's open chevron, `path_arrow_points`, stroked with the line) and info or angle decorations are emitted in the ordered frame, so backends do not interpret these kinds. Trend angle adds a 60 px dotted horizontal reference from its first anchor, a dotted arc sweeping to the line, and a signed angle label (counter-clockwise positive). Info line paints one statistics card with the same floating-layer chrome as the Delta Tooltip, chosen from the painted background (`--surface-secondary` fill, 1 px `--border-secondary` edge, `--radius-xl` corners, `--text-default` values, `--text-secondary` icons, 12/16 px type) beside the segment midpoint, on the side the line leaves free and clamped inside the pane; its rows, each led by a frame-drawn icon, list the visible price change, percent and tick metrics, the bar count, elapsed duration and pixel distance, and the angle. Parallel, flat-boundary, and disjoint channels resolve their boundaries once for shared hit testing and fill plus stroke emission; their defining anchors remain the editable, persisted geometry. Regression trend selects a logical window from two anchors, fits the primary or explicitly selected same-scale source's finite closes, and derives residual standard-deviation bands. Its source identity, deviation setting, and derived media geometry are engine-owned; series changes invalidate the retained drawing frame and source generations invalidate the drawing geometry cache.

Fibonacci retracement resolves seven default horizontal levels from two anchors; extension projects a price and time swing from a third anchor, channel offsets a sloped baseline, time zones and trend time project vertical levels from a measured interval, the speed fan projects sloped levels from a shared pivot, speed arcs and circles sample concentric levels around the second anchor, the spiral samples bounded logarithmic turns from the first anchor, and the wedge samples concentric arcs between its two anchor-defined side rays. Each persisted level controls visibility, color, stroke style, optional fill to the prior level, and a label. The engine tool catalog owns each tool's default stroke style: every Fibonacci tool starts with a dashed stroke and dashed levels, and every other tool starts solid. Creation options and later style edits override it per drawing, and saved drawings restore their saved styles. Projected logical bounds keep future time levels in viewport candidates without expanding every drawing to the full pane. Andrews, Schiff, modified Schiff, and inside pitchforks derive distinct median origins and parallel level tines from three anchors; pitchfan uses the same level and frame contract for rays through the outer anchors.

Gann box resolves two anchors into a price and time grid with styled levels. Gann square adds independently styled and bounded angle rays and quarter arcs to that grid; Gann square fixed resolves a square media-space box from the anchors. The three level families have separate schema, patch, persistence, and fill-between controls. Gann fan projects nine proportional angle rays from its pivot to the pane edge. The shared geometry is used by frame construction and precise hit testing.

Fibonacci, pitchfork, and Gann level tools expose reverse, price/value/percent label visibility, and label alignment through their typed drawing schema and persisted options. Retracement, extension, and channel levels can interpolate positive prices geometrically on request; their frame and hit paths use the same result. Reversal mirrors normalized levels, sends time-zone levels to the opposite side of their pivot, and reciprocates positive Gann fan ratios. Drawing bounds include visible projected levels so a level can enter the viewport even when its anchors are outside it. Position drawings retain their dedicated target, entry, and stop statistics instead of exposing these generic level controls.

Projection uses two anchors for a pivot and a future target; the target's time and price set the horizontal horizon and projected height together. The engine resolves its filled sector to a shared triangle for rendering and hit testing.

Forecast uses two anchors for entry and a future target. The engine checks the primary same-scale source's high or low through the target logical slot; the frame labels a reached target, an expired horizon, or a pending forecast. This status is derived from current chart data and is not persisted separately from the editable anchors.

Bars pattern captures at most 512 finite OHLC rows from a source window into the drawing when placement commits. A third anchor moves the frozen copy without reading the source again. Horizontal and vertical mirroring and bar or selected-price line modes are schema-backed style options. The bounded snapshot is persisted with the drawing and carried through clipboard and cross-cell sync payloads, so a destination chart need not hold the source data. Frame construction and precise hit testing project that same snapshot through the active price scale. Moving a source-window anchor recaptures it when the edit commits; moving the target anchor leaves the snapshot intact.

Cyclic lines and time cycles derive repeated vertical marks from two anchors, limit visible marks to 256, and share the same generation for frame output and hit testing. The sine line samples a viewport-clipped quarter-cycle interval into at most 512 segments; hit testing probes those same segments. Harmonic and chart patterns and Elliott waves are ordered, editable anchor paths with engine-owned vertex labels. Point labels never sit on their own drawing's strokes: `clear_label_center` places a label in the widest opening between the strokes through its point, along that opening's bisector, and steps outward until the whole text box clears them (vertex labels go above peaks, below troughs, past path ends; pitchfork level labels clear both the tine and its base; Fibonacci arc labels sit outside each arc where its radius runs vertically, so concentric levels stack). Horizontal Fibonacci levels label above the line, clear of it along the whole run; sloped levels (channel parallels) label just beyond their own end, past the extent every parallel shares; Gann box and square levels label on the box border (price levels left of it, time levels below), outside the fans and arcs, skipping a border label that would overlap one already placed. Elliott degree is validated with the drawing patch, exposed in its schema, and persisted with the drawing; every executor paints the resulting text from the frame. Polyline and highlighter reuse the variable-point placement classes; the highlighter's alpha and width are lowered in the shared frame. Rotated rectangles, ellipses, circles, triangles, arcs, and quadratic or cubic curves also resolve into shared media-space geometry before either frame lowering or precise hit testing. Curves interpolate their anchors (the quadratic passes through its middle anchor, the cubic through both inner anchors), so every anchor lies on the stroke. The ellipse uses the `BoundsEdges` handle policy: only the four edge midpoints of its bounds, which lie on the outline, are handles, and each resizes one bound like the rectangle's edge handles.

Anchored text stores normalized pane coordinates captured from its placement click, so time and price scale changes do not move it; drag, undo, coordinate patches, hit testing, and persistence use that same screen position. Notes, comments, callouts, price notes, and signposts are box annotations resolved by one engine layout (`ChartEngine::annotation_layout`, drawings/annotations.rs) that frame construction, precise hit testing, and the text-editor layout all read, so the painted box, its grab area, and the caret coincide. Box size follows the measured text block (the widest line, by one 1.2em line box per line) or the muted "Add text" placeholder while empty. A note hangs its box from its second anchor (top center) with a leader to its first; a comment is a speech bubble whose square bottom-left corner is its anchor; a callout is one shape: an opaque tint (the drawing color over the chart background) fills a box on its second anchor plus a tail tucked into it from the edge facing the tip, and one closed outline strokes box and tail together, starting mid-way along the opposite edge so its ends meet on a straight run; the tip is the only handle; a price note tags its first anchor's formatted price above a line to its second and opens no editor; a signpost drops from one click (a single-click preset whose box sits 96 px above the bar) with a vertical post and one square handle on the post top. Unset box colors follow the painted theme's tokens or the drawing color at frame time. One-anchor notes and price notes saved before the second anchor existed still load and paint their box on that anchor. Price labels emit and hit one rounded bubble above-right of their anchor whose tail ends on the anchor, with engine-formatted price text unless overridden; frame layout and hit testing share `price_label_layout`. Flags resolve filled pennant geometry and a stem in the engine, including their hit areas and viewport padding. The engine ships 59 built-in solid icons (`drawings/icons.rs`, a curated MIT-licensed Phosphor Icons fill subset with its notice): one nonzero-filled SVG path each on a 256-unit grid. The engine flattens the path (full `M L H V C S Q T A Z` syntax) at the shared 0.1 px curve tolerance and rasterizes exact-area anti-aliased coverage in the drawing color at the icon's whole-device-pixel size on a pixel-aligned square, emitting one image primitive, so every executor paints identical pixels without resampling (as with the crosshair icon). A per-chart least-recently-used cache keeps at most 64 rasters keyed by icon, device size, and color, with image keys from a range disjoint from registered images and the crosshair asset. Arrow markers paint the solid arrow icons with the tip on the anchor and an editable `icon_size`. Selected icon stamps and arrow markers show a 1 px frame on their box with four round corner handles (`DrawingHandleMode::IconBox`, `ChartEngine::icon_box`); a corner drag scales the size uniformly about the anchor (a stamp's center, an arrow's tip) within 8 to 256 px, records one undoable change, and restores the size on cancel. Icon stamps store a bounded name and a display size of 8 to 256 px; the name resolves to a host-registered image first, then a built-in icon, and otherwise a colored placeholder. `ChartEngine::builtin_drawing_icons` (package `builtin_drawing_icons()`) lists the catalog with inline SVG of the same path, so host pickers show exactly what the chart paints. A chart-local RGBA8 registry holds at most 32 images of up to 96 by 96 pixels. Persistence keeps the name, while hosts register image bytes again after load. Registered images and built-in icons both reach GPUI, WebGPU, Canvas2D, and native executors as ordered image primitives. GPUI and Canvas2D retain up to 64 decoded raster resources each, covering all chart-local stamps plus other chart images without steady-state stamp churn.

When a historical insertion, removal, series replacement, or retention trim changes merged logical indices, the engine rebases every drawing-semantic logical snapshot through the data layer's common-timestamp mapping: committed anchors, pending creation anchors and preview, active brush points, active drag start and current snapshots, and both drawing-history stacks. Non-time footprint rebuilds use the bar sequence's full-resolution open/close microsecond identity mapping instead of row keys or truncated seconds, including fractional anchors between bars. Common timestamps map exactly, fractional positions interpolate between them, positions outside their extent extrapolate with slope one, and a replacement with no common timestamp is identity. The transient mapping retains only slope-change breakpoints. Pixel drag/brush baselines refresh immediately for input continuity and once more after the next frame settles layout and autoscale. This maintenance mutation creates no drawing-history command. Non-time drawings persist an optional bounded anchor-time sidecar (open/close microseconds plus the occurrence ordinal among consecutive bars sharing that identity) alongside their logical/price anchors; legacy documents omit it and retain their existing behavior, while restored sidecars resolve when the host installs the matching sequence, clamping to the run's last bar when a rebuild formed fewer bars for that source time.
Hosts that persist drawings apart from chart state use the versioned drawings document (`ChartEngine::export_drawings_json` / `import_drawings_json`, `drawings/document.rs`). Each anchor carries the chart position it denotes: on a time axis the UTC time (bar open times inside the loaded bars, whole projection steps beyond either edge, linear between), on a sequence axis the anchor's bar identity. Import validates the whole document first, then atomically replaces every drawing (locks, options, and frozen bars-pattern bars included), resolves anchors against the receiving chart's bars, defers time anchors until a chart without bars receives data, and resets drawing history, so a restore is never undoable and shapes keep their time extent across history windows, intervals, and sessions.

Each chart also owns one bounded runtime-only history (`history.rs`, `ChartHistory`) of the last
100 committed edits, shared by drawings, engine indicators and host edits so undo and redo always
step the newest change. Drawing entries are semantic create, delete, anchor, style, and clear
operations. Pointer-move samples mutate the active drag snapshot without adding commands; pointer-up
records one start-to-end update. Adding or removing an indicator binding (with every binding derived
from it, in creation order), clearing all bindings, and adding or removing a volume profile each
record one entry holding the kind, sources, input, output styles, pane placement and slot; bindings
removed because their host source series left are not recorded. Undo and redo recreate a binding
through the ordinary add path under fresh output identities (a removed identity is never reused),
remap every remaining entry to them, and report each effect as a `ChartHistoryChange` drained with
`take_history_changes` after one `ChartInputEvent::HistoryChanged`. Hosts record edits to objects
they own through `record_host_edit` with an opaque payload the engine keeps and orders but never
interprets; `begin_history_group`/`end_history_group` commit several edits as one step. A step
whose objects are gone is skipped. Undo/redo rebuilds only the affected runtime state, a new
mutation clears the redo branch, pane removal, swap and move remap recorded drawings, imports reset
the history, and persistence never contains either stack.

B2 extends that owner boundary with a versioned typed drawing contract. `drawing_contract.rs`
defines bounded property descriptors, interval visibility, line caps, magnet modes, labels,
levels, templates, clipboard payloads, and revisioned sync payloads. The live `Drawing` remains
the sole source of truth; its common snapshot and discriminated kind-option projection are
computed views, so a property panel cannot create a second state model. Patches validate all
bounded contract fields on a clone before installation and record one undo entry per semantic
change. The shared resolved-geometry path applies line extensions and is consumed by both frame
emission and hit testing. Hidden or interval-ineligible drawings remain in persistence and the
object tree but are excluded from rendering and hit testing; locked drawings remain selectable
but cannot be edited. One predicate (`drawing_shown`) combines a drawing's own `visible` flag,
its interval range and the chart-wide drawing layer switch, and every drawing frame layer, axis
view, hit test, text-edit target and marquee test applies it. `set_drawings_hidden` is that switch:
view state outside the drawings document, sync revision and history (hosts persist it), which
leaves every drawing's own flag untouched, so drawings hidden one by one stay hidden when the
layer shows again. Hiding abandons a drawing drag, selection box or capture, commits held keyboard
moves and an open text edit, disarms the tool, cancels any creation, and clears drawing selection
and hover; while hidden nothing selects or hovers a drawing. Arming a tool
(`set_drawing_tool`, `drawing_create_begin`) shows the layer again, so nothing is drawn
invisibly; hosts read `drawings_hidden()` after arming. `show_hidden_drawings` sets `visible`
on every individually hidden drawing as one `BatchUpdate` undo step, and
`hidden_drawing_count` lets hosts enable that command. Selection, clone/copy/paste, z-order, group operations, bulk removal, and
sync are chart-owned and bounded, with sync IDs/revisions preventing stale or echoed updates.
Named templates are validated data rather than host-side drawing copies. V1/V2 persistence keeps
these fields optional for lossless migration of existing layouts, while browser/WASM exposes the
same schema, template, object-tree, and payload operations as the native engine.

The property schema (contract revision 2) is the single description a host settings surface and
floating drawing toolbar render from. `drawing_property_schema(kind)` lists only the options that
kind paints, each with a label, a settings group (inputs, style, text, coordinates, visibility, or
general identity/state), bounds or choices, a toolbar flag, and a default read from the kind's
factory options, plus per-anchor price/time editability for a coordinates editor. A test holds
every listed property to being a stored option that accepts its own default, so the schema cannot
advertise a control the engine ignores. Hosts therefore never switch on concrete kinds. An unset
color option follows the theme or the drawing's stroke, so `drawing_painted_colors_json` reports
the color the frame actually paints for each color property, resolved by the same functions the
frame uses; swatches show it while patches keep writing the stored option. Templates
carry style only: identity, content, state, and data bindings (name, text, lock, visibility,
z-order, intervals, positions, sources) are stripped on save and apply. A settings session
(`begin_drawing_options_edit`, then commit or cancel) applies option and anchor edits live but
records one undo entry on commit, and cancel restores the opening snapshot without history; undo,
redo, removal, or opening another session commits it first. `set_drawing_anchor` moves one anchor
by price and UTC time through the same validation as point replacement. A double-click on the
selected drawing that opens no text editor queues `DrawingSettingsRequested` for the host. The
settings session and anchor operations are native engine APIs; the browser package does not
expose them yet and ignores the settings-request event.

Versioned persistence is an engine-owned semantic DTO boundary, never serialization of live engine
structs. Financial-only charts continue to export V1 with ordered pane topology and built-in
drawings only. V2 adds pane horizontal domains, general axes, typed general datasets (including
row identities and labels), general series bindings, and chart options. V1 restoration and its
fixtures remain unchanged; V2 validates on a detached engine before committing general state and
rebuilds browser series handles from an engine catalog. Pane persistence identity is
separate from live `PaneId`: import preserves document references while issuing fresh monotonic live
IDs, so pre-import pane and price-scale handles become stale. The complete document is size-bounded,
parsed, and validated before one transactional install; drawing bounds, candidates, and geometry are
rebuilt once from anchors. Financial market history and series/indicator definitions, extensions,
callbacks, and every runtime cache remain host-owned or derived. Unknown versions and semantic kinds
fail structurally without mutation.

Named price-scale descriptors and series bindings remain host-owned configuration and are not added
to chart-state V1. A restoring host recreates pane-local named scales before reinstalling or rebinding
its series.

The browser split grid is the active-chart router. Its stable workspace cell ID decides which
independent chart receives a global drawing tool, document shortcut, or view reset; the receiving
chart retains all drawing selection, hit testing, mutation semantics, and history. An armed toolbar
tool migrates between active cells, but drawing selection never does. The grid's host-facing
workspace state is a small composition of the validated generic split layout, optional active/stable
cell identity, and one unchanged chart persistence V1 document per cell. Optional instrument identities are opaque
host strings. The host stores this composition and restores market history, subscriptions, and
host-owned series/indicator definitions after the grid restores each Aeris chart document.
Native and browser hosts restore that generic layout through the same typed workspace transaction.
Hosts may issue nonzero stable `u64` cell identities when creating or splitting a workspace; the
engine validates uniqueness and overflow before mutation, owns boundary lookup and absolute resize,
and projects normalized legacy basis-point weights. A host must not replay splits or maintain a
parallel engine-cell-to-host-pane identity map.

### `aeris_charts_render`

Backend-neutral drawing primitives, colors, geometry, bar-width rules, and the ordered `DrawList`. This is the contract shared by every renderer. Pixel snapping, primitive ordering, clipping intent, and geometry must be decided before backend execution whenever possible. Curved polylines expand their Catmull-Rom spline adaptively by device-px interval length — intervals already a few pixels long render as their chord (dense freehand brush samples), long sparse intervals keep up to 16 segments — and round joins are emitted only where a turn opens a visible wedge, so tessellation volume stays proportional to what the pixels can show on every backend. Area fills split segments where their line crosses the base, and band fills use shared crossing triangles where their upper and lower lines swap; neither GPU paints overlapping bow-tie triangles. `line::build_area_fill` records which segments cross, and GPUI traces each resulting lobe separately for its edge fringe from that list rather than by comparing coordinates. Polyline strokes for the GPU backends come from one shared anti-aliased stroker (`line::stroke_aa`): a solid core ending half a device pixel inside the nominal edge, a centered one-pixel coverage transition, faded butt caps, and round joins that fill only the outer wedge of a turn. Neighboring segment triangles are clipped at each joint bisector so translucent inner turns cannot blend twice. A joint clips only when both neighbors extend past the inner geometry each must cover for the other, decided from a fixed four-segment window without allocation; sharp turns between short segments (dense zig-zags, wide strokes) keep both segments whole, accepting a doubly blended inner turn instead of an uncovered notch. Before tessellating, the stroker streams its points through a sleeve simplifier (`STROKE_SIMPLIFY_TOLERANCE_PX`, a quarter device pixel): a point is dropped only while every skipped point stays within that distance of the kept chord and ahead of its start, so spikes, reversals, NaN breaks, and both endpoints survive exactly. A run also ends where consecutive points are a whole device pixel or more apart, so a line at ordinary bar spacing keeps every point and its kept set cannot depend on which point the line starts at while bars scroll past the pane edge. A zoomed-out line with several points per pixel column therefore tessellates in proportion to its visible turns rather than its sample count, with no allocation. It emits each vertex with a signed edge distance, and each executor chooses the encoding — WebGPU multiplies vertex alpha by coverage on top of MSAA, GPUI writes the path shader `st` channel — so both backends tessellate identical geometry. Line points are never snapped to the pixel grid: sub-pixel positions plus coverage are what keep diagonals smooth. The shared draw-list admission rule drops circles with non-finite or non-positive radii and polylines with non-finite or non-positive widths before any executor changes paint state. The Canvas2D contract strokes with round joins and butt caps, matching the reference line renderer. `line::round_rect_polygon` is likewise the single rounded-rectangle tessellation for WebGPU and GPUI, with corner chords scaled to the device radius. For an inside border, `line::round_rect_border` returns the ring triangles together with the outer and inner contours; both executors fan the inner fill over exactly the ring's inner vertices, so fill and ring share their boundary at rounded corners. Shared `line::circle_segments` bounds full-circle chord error to 0.1 device pixel through radius 200, with a 256-segment work cap, and supplies disc, ring, and native arc tessellation.

`Prim::Polyline` dash and dot spans follow the expanded simple, stepped, or curved path through
the shared `line::dash_split` routine; GPUI and WebGPU do not invent separate phase rules. The
walk is capped at `MAX_DASH_STEPS`: a pattern too fine for the path strokes solid, and a
non-finite path length strokes nothing, so host-supplied widths and coordinates cannot stall a
frame.
`Prim::ColorMesh` is a triangle mesh in the pane point pool with one color per triangle.
`draw_list::color_mesh_runs` splits it into maximal same-color runs in paint order, each with
`Prim::MeshFill` semantics, and every executor consumes those runs: Canvas2D (and native
tiny-skia, which runs the Canvas2D executor) fills one path per run, GPUI paints one mesh per run,
and WebGPU appends each run's triangles to its ordered triangle batch. Runs composite source-over
in order, so the engine's depth-sorted 3D scene reads the same on every backend.
`Prim::Image` carries immutable straight-alpha RGBA8 pixels, a texel-space `source` rectangle
mapped onto the destination `rect`, and an `ImageSampling` mode. Its destination edges snap with
the shared device-pixel rule; scaled pixels use bilinear sampling unless the primitive asks for
`Nearest`. Every executor skips a primitive whose source is empty or leaves the image
(`RasterImage::contains_source`), so only the requested texels paint. Canvas2D passes the source to
`drawImage`, WebGPU maps it to sub-UVs inside the atlas slot and draws nearest images on a separate
nearest-sampler pipeline over the same quad buffer, and native maps it through a nearest or bilinear
pattern shader. GPUI's sprite sampler is linear only, so nearest images upload with each texel
replicated by the smallest power of two at or above the device magnification (capped at a
4096-pixel upload edge), which keeps cell edges hard. The GPUI raster cache is bounded to 64 entries
and 64 MiB; evicted images are released from the GPUI sprite atlas at the start of the next paint.
`quantize_image_opacity` in
`draw_list.rs` clamps and rounds opacity to 8-bit alpha before every executor paints; zero-byte
opacity skips drawing, atlas upload, and GPUI sprite/cache creation. GPUI converts cached RGBA bytes
to its BGRA image-upload order once and keys by the opacity byte, while WebGPU and native/Canvas2D
keep their respective platform encodings behind the same frame contract.

### `aeris_charts_render_gpui`

The native GPUI executor. It converts the prepared primitive stream into GPUI scene operations and owns GPUI-specific text, image caches, geometry conversion, backend metrics, and fixtures. It must not fork chart behavior or recalculate engine geometry. The element's top-left corner is snapped to the device-pixel grid before device coordinates are divided into logical px, so a scrolled or fractionally laid-out chart keeps every integer-aligned rule exactly on whole device pixels instead of antialiasing it across two lighter ones.

Its `input` module is the one GPUI adapter for the engine input controller, shared by every GPUI host (the `gpui_probe` example and Aeris Terminal). `GpuiChartInput` converts GPUI mouse, wheel (native line units mapped to the shared DOM-equivalent wheel scale), trackpad pinch, modifier, and key events into engine input against the chart canvas's top-left window position (`set_canvas_bounds`) and a monotonic clock; `cursor_style` is the single `ChartCursor` → `CursorStyle` mapping (on Windows, whose GPUI backend draws hand cursors as the arrow, vertically dragged trading lines use the vertical-resize cursor); `text_edit_key` applies platform text-editing conventions to the engine typing session (Shift+Enter breaks the line, Enter commits, Up/Down move between lines), with clipboard shortcuts layered on in `key_down` and pasted line breaks kept; and `install_text_metrics` installs the native text measurer and cap-height metric. A host binds each GPUI listener with one adapter call and never routes chart input itself. The repository's interactive Linux probes enable GPUI's Wayland and X11 platforms; macOS and Windows continue through GPUI's native platform selection. CI compiles and tests the GPUI backend on all three operating systems.

GPUI's path pass cannot rely on MSAA — its sample count is picked from the surface and can fall back to 1x on Linux — so stroke, disc, ring, and filled-mesh boundary geometry, including both edges of inside rounded-rectangle borders, carry a per-vertex Loop-Blinn signed-distance encoding in the path shader's `st` coordinates. Area fills paint their exact-bounds gradient core followed immediately by a separate coverage fringe with remapped stops; this keeps GPUI's bounds-relative gradient from shifting when the edge expands by one device pixel. Polyline geometry comes from the shared `line::stroke_aa` stroker; GPUI only maps its signed distances onto `st`. Polyline strokes keep `s` constant and encode signed device-pixel distance in `t`, which is compatible with GPUI's Windows solid-triangle branch; their one-pixel coverage transition is centered on the nominal edge so integrated coverage remains the requested width. Ring strokes use the same constant-s, centered coverage encoding as polylines, preventing Windows from treating the antialiasing fringe as solid stroke. Filled discs use the same constant-s, centered coverage transition, so their integrated area matches the requested radius even when path MSAA is unavailable. A mesh larger than a bounded chunk is split into multiple GPUI paths so one stroke cannot overflow GPUI's fixed path instance buffer and trigger its grow-and-redraw retry loop; the mesh is a triangle soup, so coverage and paint order are unchanged.

GPUI submits every plain quad as its own primitive and every path batch as a separate GPU pass (on DirectX each clears and resolves a full-window MSAA target), so dense candles and volume bars must not reach it one by one or split into one batch per color change. `quad_batch::QuadBatcher` partitions each run of at least `QUAD_BATCH_THRESHOLD` plain quads (solid fill, square corners, no border; a gradient resolves against its own bounds and never merges) into paint groups: a quad may move ahead of an earlier one only when their device rectangles do not overlap or both are the same opaque paint. Overlap is found through bounded x-buckets with a work cap; past the cap or the group cap the batcher falls back to merging only adjacent equal opaque quads. Each group of the threshold size or more becomes one two-triangle-per-quad path, smaller groups stay plain quads, so alternating up/down bars become two paths while translucent overlaps keep their order. Pixel-compositor tests check that every grouping composites identically to the original order.

An interactive GPUI host requests another animation frame only for active engine animation or an explicit finite measurement run. Idle charts stop scheduling frames. The executor retains its lowered `ScenePlan`; a host presentation that does not change the canonical engine frame can repaint that plan without lowering every primitive again.
The `gpui_probe` and browser render paths prepare their viewport, base axis labels, and retained
pane frame through `ChartEngine::prepare_financial_frame_with_measure`; each supplies native glyph
widths. The engine caps time-axis labels using the resolved painted axis font size. GPUI lowers the
axis primitives in that operation; the browser inserts host plugin labels into the returned base
axis frame first, then lowers the final axis layer. Browser public API mutations use that same
operation's layout-only phase when synchronous getters need settled geometry before render;
incremental render layout grows axes without shrinking them. An eager layout-only resize
invalidates coordinate-dependent retained layers after settling layout, even when the size
was already installed by the host; the following full frame rebuilds marks and axes at
the new size without requiring a data mutation or repeating the layout pass.
Axis label text and trading readouts share the engine's `set_text_cap_center` metric. The engine
requests it at each painted run's exact size, family, and weight and applies the correction before
device-pixel encoding. Browser Canvas2D measures a capital's ink against its `middle` baseline; GPUI
supplies the native shaper's ascent, descent, and cap height. Neither host selects a separate per-label
baseline correction.

The interactive `gpui_probe` example and `examples/web_demo` keep demo controls in a separate,
scrolling inspector so adding control groups does not reduce chart height. Section navigation,
inspector visibility, and responsive shell layout belong to these example hosts. GPUI uses its
native scroll and keyboard-focus facilities; the browser uses semantic headings, labeled controls,
and a dismissible compact inspector. The browser inspector shows one panel at a time (Indicators,
Drawings, Series, Lab, Workspace, Appearance), selected from the tool rail or the `?panel=` URL
parameter; drawing tools are grouped by category inside the Drawings panel. The browser demo's
optional Live mode (header toggle or `?live=1`, never under runtime fixtures) runs a simulated
market in a Web Worker and applies its batches once per animation frame through the public API
only: trade-stream updates, bar and volume updates, bid/ask, and depth updates. Demo comparison
series follow the main series type and are placed through the public pane and price-scale API: on
the main scale (switched to percentage mode while any comparison shares it), on a separate left or
right scale, or in their own pane. These shells retain the
existing engine/API action paths;
the finite GPUI probe and browser runtime fixtures keep their dedicated measurement layouts.
GPUI paints rotated text through transformed SVG sprites because its shaped-line painter has no
rotation parameter. Each sprite leaves a one-em transparent margin around the measured run while
keeping the same anchor to accommodate font fallback and glyph overhang without clipping the
trend-label ink.

### `aeris_charts_render_wgpu`

The WebGPU executor. It owns quad, triangle, textured-label, atlas, blend, multisample, scissor, and GPU timing resources. GPU objects are reused across frames and rebuilt only when their actual invalidation inputs change.

### `aeris_charts_wasm`

The browser boundary. It exposes the engine through `wasm-bindgen`, decodes typed input, selects WebGPU or Canvas2D policy, executes browser frames, handles shared ring input, text measurement, workspace APIs, and browser telemetry. Its `set_locale` first switches the engine's display language from the BCP 47 tag's primary subtag (`en`, `de`, `es`, `fr`, `pt`, `ru`, `hi`, `zh`, `ja` or `ko`; English for any other tag), then injects the locale's exact `Intl.DateTimeFormat` month-name tables on top of the language's built-in ones.

The browser boundary translates data and platform events and serializes engine-owned value snapshots. It must not become a second chart engine.

It also owns the runtime license notice (`license.rs`): `license_notice(licensed)` prints one console notice per module instance unless the caller holds a commercial license key. The package calls it from `create_chart` (which also serves the grid) and `create_offscreen_chart` with the `licenseKey` chart option, which is package-level and never reaches the engine. Without a key, `create_chart` also adds the Aeris Terminal attribution logo while the chart has at least one financial-time pane (rechecked on each repaint, so a general-only chart never shows it and adding or removing a financial pane adds or removes it): a package-owned DOM link (not an engine primitive, like other host branding) placed after the canvases in the bottom-left corner of the bottom pane, offset on each repaint from the engine's `content_corner_insets()` (the left price axis and time axis of a financial bottom pane, or the plot corner inside the general axes and bottom legend of a general one), with the light- or dark-theme logo following the selected theme. It sits outside the input overlay, so the engine controller never sees its pointer events, and it is absent from image export, GPUI, native, and worker charts. The notice text, and the provenance comment in the shared `SOURCE_OVER_WGSL` shader source of `aeris_charts_render_wgpu`, are legal notices required by NOTICE; `npm run test:pack` verifies that both survive in the release `.wasm`.

### `aeris_charts_native`

The headless native executor and verification support. It uses tiny-skia for deterministic raster output, golden comparisons, examples, and release performance gates. Native rendering executes each pane's under/main/top layers against that pane's own point pool, inside its integer frame scissor; its `TinySkiaCanvas` applies the same clip to paths, rectangles, images, and glyph coverage. No flattened cross-pane point remapping is needed. Native rendering resolves the requested family, weight, and italic style from installed system fonts plus any faces a host registers with `register_font_data` (so a host with bundled fonts exports with the faces it shows on screen), falling back to sans-serif, then a fixed list of common sans-serif families, then the closest installed face ordered by style, weight, and name rather than OS enumeration order; painting, engine label hit geometry, and the public `measure_text` share the selected face and glyph advances. With no face at all, text is skipped and image export returns an error rather than panicking. Image export goes through the engine's `capture_export_frame`, which builds the pane frame and the axis/top layer directly at the requested output DPR and dimensions (a full measured layout only when the size differs from the live view), restores the live viewport and layout through a drop guard (so a panicking host measure callback cannot leave the chart at the export viewport), and invalidates the retained frame so the live host rebuilds with its own measurements; native export executes the frame background including gradients and paints the axis layer above the panes. Export is split in two: `prepare_engine_image` captures the selected frame layers on the thread that owns the chart, and `PreparedChartImage::render` (or `render_png` for encoded file bytes) rasterizes that owned data, plus host decoration prims drawn in image pixels above every pane, on any thread; `render_engine_rgba` runs both with no decoration. The optional `trim_right_axis` export policy clips only unused space beyond measured right-axis text and boxes (with two CSS pixels of breathing room), keeping pane geometry and the live view unchanged; it leaves the full requested width in place when the axis has no measurable content or a rotated title whose extent is uncertain. Hosts register bundled fonts before capture so the trim uses the same glyph advances as rasterization. Host decorations such as a product legend or branding are host presentation and stay out of the engine frame. Output is bounded to 32 million pixels. It is evidence infrastructure and the native image-export path, not a competing product model.

## TypeScript package

`packages/charts` publishes the `@aeristerminal/aeris-charts` browser API to the public npm registry. It owns WebAssembly initialization, TypeScript chart handles, DOM canvas lifecycle, resize observation, Pointer Event translation for mouse/pen, cancellable Touch Event translation for direction-dependent page-scroll arbitration, platform capture/default policy, host callbacks, themes, shortcuts, offscreen support, and grid helpers. The root entry remains framework-neutral. The optional `@aeristerminal/aeris-charts/react` entry is a thin lifecycle/reconciliation adapter over those same public chart handles: React mounts one ordinary chart, applies option/data changes to retained engine objects, and disposes through `chart.remove()`; it owns no scale, geometry, hit-test, persistence, or rendering semantics. Its module performs no DOM work at import time, so SSR can import it without constructing a browser chart. Drawing-tool arming and pointer events cross the browser boundary through the generic engine drawing controller; the package does not classify a tool as single-point, multi-point, sequence, or freehand, nor duplicate tool-specific placement state. Touch Events normalize into the same engine resolver rather than a parallel gesture state machine; static `touch-action` stays `auto`, and the host applies the reference-informed vertical-priority direction rule after the shared slop. The touch adapter relies on Touch Events for cancellation and does not capture touch identifiers through Pointer Events; browsers may reuse an identifier and release implicit pointer capture before `touchend`, which must not cancel a still-live touch press. Wheel samples retain floating-point deltas; `wheel_behavior: "auto"` independently maps vertical deltas to time zoom and horizontal deltas to time pan on every chart surface. The zoom anchor is engine-owned (`ChartEngine::wheel_zoom_time_scale`, reached through the input controller by GPUI, browser DOM, and offscreen wheel events): an ordinary notch changes bar spacing by exactly 10%, a sample saturates at one notch so coalesced fast spins stay controlled, and, because `right_bar_stays_on_scroll` defaults to `true`, the right offset in bars is preserved so the latest bars stay put; horizontal deltas pan 80 px per normalized notch; price-axis drag-to-scale runs at 0.8 of the reference rate; Ctrl/Cmd + wheel (including macOS trackpad pinch) zooms around the pointer. Two-touch pinch in browser and offscreen workers is recognized by the controller's touch resolver from ordinary pointer input, and native trackpad pinch calls `ChartEngine::input_pinch`; both are direct manipulation and always zoom around the fixed starting centroid. Pinch enablement is independent of wheel zoom. Explicit `"pan"`/`"zoom"` modes remain host overrides. Auto mode zooms the time scale over a price axis by default; `price_axis_wheel_zoom` opts both browser and offscreen hosts into axis zoom through the same engine controller.

Browser accessibility is chart-owned, enabled by default, and represented by one singleton controller exposed through `chart.accessibility()`. `enable_accessibility(chart, options)` configures that same controller for compatibility. The chart container is a named group; canvases are hidden from assistive technology and each pane has one complete application-style keyboard surface. Default streaming announcements are off, user-driven navigation/actions remain announced, visible data queries are capped at 512 on-demand logical points, and only the active series owns one engine-rendered focus primitive. Accessibility focus/edit state is runtime-only and is never persisted. Pointer interaction updates ordinary chart selection and hover without moving DOM focus into the application surface; keyboard traversal and explicit accessibility API calls own its visible focus. Forced colors, higher contrast, reduced motion, locale, host names, and visible focus are resolved at the host boundary; the shared engine retains exact focus geometry and keyboard drawing mutations use the same drawing history/rollback path as pointer input.

Auto-size keeps `ResizeObserver`'s exact device-pixel path. A resolution media-query watcher plus orientation/fullscreen fallbacks re-run sizing when DPR changes without a CSS-bounds change; resize reprojects semantic state and does not create new object identities. While auto-size is active, manual `resize` calls are ignored. Disabling it disconnects the engine-owned observer and returns authority to manual sizing; re-enabling immediately adopts the current container. Hidden or detached containers retain the last usable size and adopt their new bounds when revealed. While auto-size is active the canvases fill their container (`100%` by `100%`) and are never moved or resized by script: the browser snaps each canvas onto the device-pixel grid itself and displays a backing store equal to the canvas's own device-pixel content box one to one. The engine therefore observes the overlay canvas, not the container, and sizes every backing store to that canvas's reported `devicePixelContentBoxSize`, so 1px rules stay one device pixel at 90%, 110%, 125%, 133%, 150%, and 175% scaling, at fractional layout positions, and inside scroll containers. Script placement (a sub-pixel translate or a CSS box pinned to `bitmap / devicePixelRatio`) defeats that snapping and makes the compositor resample the whole chart. A ratio-only change that never reaches the observer runs `refresh_auto_size`, which keeps the last observed device box when the CSS size and ratio still match it and otherwise uses `round(css × ratio)`. Disabling auto-size pins the canvases at the CSS size they last rendered. Manual sizing sets the CSS box and `round(css × ratio)` backing store directly. `device_pixel_sharpness.spec.mjs` launches Chromium at real forced device scale factors and fails when the composited screenshot blends chart pixels. The engine ratio is the device width over the CSS width; the CSS height is kept when it rounds onto the observed device height and is otherwise replaced by device height over that ratio, so the engine's `round(media × ratio)` always lands exactly on the canvas backing store and the WebGPU surface is never stretched by a one-pixel height mismatch at fractional ratios. Engines without `devicePixelContentBoxSize` (WebKit) size the backing store to `round(css × ratio)`. Pointer input and every public media coordinate stay relative to the container.

The package also ships `aeris_charts.css` as the portable host design system: the applicable subset of the platform design system (`platform-CSS.md` is the user-supplied source of truth) with its token names and values unchanged. Charts consumes the surface (`--surface-primary`, `--surface-secondary`, `--surface-control`), border (`--border-primary`, `--border-secondary`, `--border-divider` and their hover/strong states), text (`--text-primary`, `--text-secondary`, `--text-tertiary`, `--text-default`, `--text-inverse`, `--text-positive`, `--text-negative`), interaction, accent (`--accent`, formerly "primary", with its hover/active/subtle states and `--ring-primary` focus), danger/warning, `--positive`/`--negative` data, radius, and typography (`--font-sans` TWK Lausanne, `--font-mono` Geist Mono) roles. The light `--text-secondary` (#707776) reaches 4.58:1 on the white chart surface but 4.08:1 on the light `--surface-secondary` tooltip fill, an accepted design-system decision; every other text role meets WCAG AA 4.5:1 on the surfaces it sits on. The published package does not include a webfont, so hosts that do not ship the faces fall back to the generic family. Native CPU text selects installed faces for the requested family, weight, and italic style; the native golden scene masks its text region for the exact bitmap comparison and separately requires visible glyph ink across system fonts. Backend-facing roles have deterministic opaque-sRGB values in `crates/aeris_charts_core/style_tokens.json`, keyed by the design-system token names (light and dark must define the same keys) with `color-mix` results precomputed (`accent_subtle`) or expressed as alphas (`accent_hover`, the 0.8 order-book fill, the 28% order-book edge fade): the chart pane is `--surface-primary`, axis and legend text `--text-default`, axis rules and pane separators `--border-primary` with `--border-primary-hover` on separator hover, grid lines the `--border-divider` hairline, the crosshair line `--border-divider-strong` (dashed), crosshair labels `--button-inverse-bg` in light and `--active-bg` in dark, candles and every market up/down default `--positive`/`--negative`, focus and selection `--accent`, controls `--radius-md`, and floating cards and tooltips `--radius-xl`. `aeris_charts_core` owns and compiles that file into the defaults used by every engine and backend; generated constants keep the token names (`LIGHT_SURFACE_PRIMARY_CSS`, `DARK_ACCENT_RGB`, `DEFAULT_POSITIVE_RGB`, `RADIUS_MD`, `FONT_SANS`). Axis borders and visible pane separators both project the engine's 1 CSS px border width onto the device-pixel grid; host DOM chrome draws the same fixed 1 px borders, and the CSS `--border-width: 1px` token states that same canonical width; the separator hover target stays independently expanded for interaction. The TypeScript package imports the same source at build time for host theming and workspace divider projection. The core crate therefore remains independently packageable without reaching into a browser-package directory, and the tokens resolve before frame construction rather than through demo or renderer overrides. Canonical engine grid lines retain their dashed style and divider color but ship disabled; hosts and deterministic parity fixtures may opt either family in explicitly. A `v*` tag matching the package version publishes the verified artifact to the public npm registry with provenance, through npm trusted publishing from `publish.yml`.

The package preserves its complete `snake_case` surface and adds camel-case aliases for the common JavaScript chart/series/scale lifecycle without creating parallel state or handles. Financial and general series use the same chart object and ordered frame. Data crosses into WebAssembly in typed columns or bounded shared-ring layouts rather than per-point object calls on hot paths. Typed update batches transfer their sanitized owned columns to the engine's batch entry point; the browser wrapper never loops through the single-row engine API. The published artifact exports the optimized WASM asset explicitly and the generated glue also resolves that sibling asset by `import.meta.url`; source-tree `pkg/`, crate, benchmark, and demo paths are not runtime dependencies. `examples/web_demo` remains an integration and parity test host, while `examples/all_in_one` contains consumer-facing framework-neutral and React compositions.

The package ships two builds of the same crates because the compressed standard WebAssembly module is close to its measured size ceiling. `@aeristerminal/aeris-charts` and `/react` load the standard module (`dist/aeris_charts_wasm_bg.wasm`). `@aeristerminal/aeris-charts/complete` and `/complete/react` load `dist/aeris_charts_wasm_complete_bg.wasm`, which is compiled with the `complete` Cargo feature of `aeris_charts_engine` (forwarded by `aeris_charts_wasm`'s own `complete` feature). It is the only Cargo feature. It gates whole chart-family modules and the options and data shapes only those families read (for G11, the `stats` options object and matrix datasets; for G12, the relationship and hierarchy layout modules, their inputs, and the hierarchy, network and word cloud series options; for G13, the map decode, projection, triangulation, layout and view modules and the `map_view` series option), never shared options, defaults or behavior, so every family that both builds contain must produce the same frames, hits, events and persisted state in either build. Rust hosts (GPUI, native) enable the same feature on their `aeris_charts_engine` dependency. `scripts/build_wasm.mjs` runs `wasm-pack` once per build with the same release profile and wasm-opt flags, into `pkg/` and `pkg_complete/`. Its `--out-name` sets the sibling `.wasm` file that each generated glue module resolves through `import.meta.url`. `scripts/build_js.mjs` bundles the same TypeScript sources four times. `src/complete.ts` and `src/complete_react.ts` only re-export the root and React entries; the complete bundles resolve the generated glue to `pkg_complete/` and the React adapter's core import to `./complete.js`. Both builds share one set of declarations. `./complete/wasm` exports the complete module for bundlers that pass an explicit `init_wasm` URL.

The engine reports its build through `ChartEngine::build_includes_complete_families()`, exported to WASM as `build_includes_complete_families`. The package records the answer once at initialization and exposes it as `build_variant()`. A family whose module is gated registers its creation kind in `complete_only_families` (`src/build_variant.ts`). `add_series` and `add_layout_series` call `require_family_in_build` before any engine mutation, so creating a complete-only family through the standard build fails atomically with an `AerisChartsError` of code `complete_build_required` that names `@aeristerminal/aeris-charts/complete`. General series options that carry a `stats` object (`add_series`, `apply_options`, pane proposals and composition) and layout series options that carry a hierarchy, network, map or word cloud option (`add_layout_series` and layout `apply_options`, through `require_layout_options_in_build`) fail the same way in the standard build, and the WASM boundary repeats these checks so non-package callers get the same typed error. Any new creation API for a complete-only family must make the same calls first.

Both builds run the package gates. `npm run test:build-variant` drives that guard with a fake complete-only family against both engine answers. `test:react-ssr` imports both React entries. `test:pack` initializes each installed entry from its own sibling module and bundles every consumer recipe against each build. `check:api` snapshots the shared declarations together with both entry declarations. `node benchmarks/benchmark.mjs size` enforces separate standard and complete JavaScript and WebAssembly ceilings from `budgets.json`; the complete ceilings rise only with measured evidence as gated families arrive, and the standard ceilings rise only with measured evidence for code both builds ship (such as the G12 `float_roundtrip` persistence fix). The npm tarball and unpacked ceilings cover both modules. Playwright's `chromium-complete` project runs the build, general-chart, G8-default, accessibility, license, G11 statistics, G12 relationship and G13 map specs against a second test server (`AERIS_CHARTS_BUILD=complete`, default port `AERIS_CHARTS_TEST_PORT + 1`, overridable by `AERIS_CHARTS_COMPLETE_TEST_PORT`), which answers the shared bundle and React-fixture paths with their complete builds (`examples/web_demo/build_react_fixtures.mjs` bundles the fixture against each build). CI also runs workspace clippy and tests with `--features aeris_charts_engine/complete`, and wasm32 clippy with `--features complete`.

`GeneralPane` still accepts keyed axis/series arrays. Its React child declarations add axes,
canonical or mapped series, data labels, and keyed references through the same reconciliation.
For a general-only React chart, `AerisChart` supplies an explicit first-pane domain and one
`GeneralPane` claims that already-created pane through `useInitialPane`. The adapter checks the
domain and exclusive ownership before installing declarations. Its cleanup empties the pane but
keeps the preserved domain for Strict Mode setup and later declarative remounts; the parent chart
still owns final disposal. Other `GeneralPane` declarations append panes as before.
Mapping application records happens once per changed source or mapper identity in the committed
effect, outside frame and hit loops. Default legend, tooltip, and brush React controls mount the
browser package's existing DOM components and detach their subscriptions with the pane. Those
components retain the pane handle and resolve its current stable pane ID/index when they refresh,
so removing an earlier pane cannot retarget them. A controlled brush clear is conditional on its
axis ID and cannot clear another axis's active brush. A composition that removes or structurally
replaces the brushed axis clears the engine brush in the same transaction and reports it so the
package notifies brush subscribers. The pane
retains chart/series/reference handles across ordinary option and data changes; structural axis
or kind changes replace only dependent objects. React maps input rows, packs them without applying
semantic rules, then sends exactly one `compose_general_pane` operation for the complete desired
axis, series, data, reference, label, visibility, and order graph. The engine validates and stages
that graph as one transaction, applies dependency-ordered removals and upserts only after validation,
and restores the prior registries, handle counters, and frame invalidation on any apply failure.
Framework-neutral callers use the same operation. Stable composition keys preserve handles across
data, presentation, visibility, binding, and reorder changes; kind, key, or structural-axis changes
replace only affected objects. Semantically unchanged React declarations skip packing, validation,
the WASM call, and repaint. An optional validation-error callback retains the prior pane and receives
the same engine error as imperative callers after a rejected composition. Chart and financial-series readiness failures
release newly acquired handles. Importing the React entry remains SSR-safe; it creates no chart
until mounted in a browser. The package smoke gate installs an npm tarball into a clean consumer
directory and bundles standalone Cartesian, standalone polar, standalone flow, mixed, linked,
and React examples from that installed package, once against the standard entries and once against
the complete entries.

Financial appearance keeps theme provenance typed in the engine. Canvas background, chart text
(layout and price-axis labels), grid, crosshair, bullish, bearish, wick, and border colors are either
semantic theme followers or explicit custom colors; theme changes retokenize only followers. Every
other implicit market up/down color (volume and up/down histograms, momentum histograms, area and
baseline defaults, markers, depth sweep markers, big trades, and volume profiles) resolves from the
painted bullish/bearish pair at frame time; a stored default equal to a compiled market token follows that
pair and keeps its alpha. Trading chrome and position tools never take that pair: order lines and
markers use the trade tokens (buy, take-profit, and executed buys `--accent`, sell and stop-loss
`--text-negative`, executed sells `--danger`, resting limits `--accent-subtle` /
`--negative-subtle` of the painted surface), and PnL plus position profit/stop zones use the
design system's gain/loss fills `--positive` / `--negative`. Depth profile bars follow the
platform order-book style: bids in `--positive` and asks in the order-book negative (`#ffacbf` in
light, `--negative` in dark), each a flat fill at 0.8 opacity inside a full-opacity 1 CSS px border
with square corners, sizes printed in `--text-primary`, and each side fading to transparent over
its last 28% away from the spread (asks toward the top, bids toward the bottom). Footprint
order-flow buy/sell colors use the same `--positive` / `--negative` pair. A raw
`applyOptions` color patch for any of these canvas roles pins it the same way until a style reset. Native hosts consume and apply the typed financial appearance transaction
and must not infer provenance by comparing resolved CSS strings, create dummy engines for defaults,
or send empty-string color sentinels to clear series overrides.

The engine also projects the ordered financial legend model from its canonical value snapshot. It
owns primary OHLC formatting and tone, native indicator output grouping (each binding's outputs in
output order, so a binding's row is titled after its first output whatever storage slots the
outputs reuse), external-study grouping,
visibility, pane placement, output labels and colors. Hosts may describe a bounded set of genuinely
product-owned series roles (for example Terminal's reusable volume series) and then map the returned
typed identities to their UI controls; they must not rebuild engine-owned groups by walking series.
A host histogram's value carries the opaque hue of the column it reads out, resolved by the same
per-point, up/down volume and solid color rule the frame draws with, so a volume legend follows the
volume columns rather than the price bars. Native indicator histograms use the same rule, so the
Volume indicator's columns and legend honor its output `up_color`/`down_color` (falling back to the
volume tint) and its simple or exponential average line reads in its own line color. The histogram
bar color behind the last-value chip, the live price line, and the crosshair marker resolves through
that same column rule, so restyled column colors reach the price axis too. Unlike the
other volume studies, a Volume binding may name its volume series as its source too, so its columns
follow traded volume where a presentation (a footprint) leaves the price rows as whitespace.

`set_indicator_binding_pane` moves every output of one binding as one engine operation, either over
its source pane on the overlay scale (Volume keeps its bottom-fifth overlay margins) or into a fresh
oscillator pane on the right scale; a pane the outputs leave empty collapses.

`chart.value_snapshot(logical_index?)` crosses WebAssembly once and returns all live series. The package adds live handles to the engine records and derives legacy crosshair `series_data` by retaining only valued entries. Engine-owned feature series expose their scalar scale projection and retain the legacy scalar event shape. Arbitrary custom-series callbacks remain host-owned: exact snapshots are null, while latest snapshots can expose only the last value recorded during a visible frame and are explicitly render-state-dependent. Symbol/exchange metadata, volume association outside VWAP bindings, bar/day change math, session calendars, visibility settings, and legend DOM remain host-owned.

The supported, experimental, internal-but-exposed, and legacy surfaces are classified in
`public_api.md`. Predictable browser failures use `AerisChartsError` with stable category codes;
clean ingestion retains a null diagnostics fast path. The generated WASM surface and benchmark/test
hooks are internal even when visible to developer tools. A deterministic declaration manifest makes
supported TypeScript surface changes explicit in CI.

`chart.remove()` is the single public browser lifecycle operation. It is idempotent and transitions the retained TypeScript handle to a disposed state after cancelling scheduling, detaching browser resources and extensions, releasing per-chart GPU state, explicitly disposing the Rust object, and calling the generated `free()`. Later operations fail with a stable disposed-state error. Offscreen charts use the same explicit dispose-then-free ordering.

## State and frame ownership

Each chart has one engine owner. Mutations invalidate only the state that changed. A frame is a deterministic snapshot of engine state for a viewport and device scale.

Coordinate-authoritative scale objects advance canonical revisions inside their mutating methods. Browser and GPUI hosts express gestures through `ChartEngine` commands; legacy direct Rust access remains coherent because it cannot bypass the scale-owned revision. `SeriesStore` likewise advances its canonical presentation revision whenever a Rust host takes mutable access, replacing read-side hashing of every style field. Retained coordinate-dependent layers are derived caches stamped with the engine's current coordinate revision. Frame assembly asserts that the grid, visible series, chrome, drawings, and interaction overlay all carry that same revision, so a frame cannot mix transforms.

On every host the engine input controller owns the complete pane/time-axis/price-axis/separator
drag state machine, separator and axis target resolution, crosshair exclusion at dividers, and wheel
pan/zoom routing. A platform adapter translates OS events and maps `ChartCursor` to one platform
cursor, and schedules repaint; it must not reproduce the gesture lifecycle or retain parallel press,
drag, hover, or cursor state.

Frame invalidation is an engine-owned generation graph. Layout, coordinates/autoscale, grid and underlay, each series, drawings (with per-drawing prim/point segments plus a trailing controller-owned creation-preview block), and interaction overlays have independent generations. Coordinate-range changes fan out to coordinate-dependent layers; a value-only current-bar update stays on its source series when autoscale bounds do not change. Ordering-only promotion (hover/selection/drag/edit) reassembles retained series layers and drawing segments without rebuilding geometry; drawing drag rebuilds the drawings layer with fresh segments while reusing the runtime per-entry cache. Public option and series-style mutation are included in the generation inputs, so direct native callers cannot bypass retention accidentally.

Series and indicator selection owns one transient engine snapshot with a single primary command target and at most 64 related output members. Engine-owned indicator bindings expand automatically; hosts may supply the bounded member identities for study groups they author outside the built-in indicator registry. Each member retains at most 128 canonical output timestamps sampled from its own full canonical start-to-end extent only on the unselected-to-selected transition. Selection-time projection determines sparse density, while endpoint-inclusive logical spacing prevents a partial-series selection treatment. Overlay rebuilds resolve every member's identities against its current canonical values and coordinates, place candlestick handles at the current body midpoint, clip offscreen handles without replacement, and discard the snapshot on deselection; LOD geometry, screen coordinates, and persistence never own selection-anchor membership.

Drawing semantic mutations reuse this graph: add/remove/style/anchor changes invalidate the drawing layer and update only the affected derived entry, while selection/hover/drag/edit promotion reassembles retained drawing segments without rebuilding geometry and selection changes additionally invalidate the overlay and axis frame for handles. Drawing selection handles are assembled at the beginning of the overlay, preserving their prior canonical order immediately after drawing bodies and before crosshair/series overlays without rebuilding unrelated drawing geometry. Temporary promotion (dragging/editing → hovered → selected → idle, hover gated by `hoveredSeriesOnTop`) never rewrites saved drawing z-order; deselection, hover leave, cancellation, or removal restores it. A selected price-spanning rectangle also emits primary-colored extent tags and a territory band on its bound price scale; those axis views follow creation, drag, and resize coordinates and disappear on deselection unless the drawing explicitly requests persistent axis views. The text tool is an exception: it emits no anchor discs — selection and hover paint the same focus border box (hover at reduced opacity), empty text paints nothing on the chart, and leaving the editor without typed text removes the drawing. Typing is an engine-owned session (`drawing_text_edit.rs`): it holds the live text and char-based caret, applies label changes through the ordinary drawing-option path, and owns Shift+Enter line breaks, Enter/blur commit, Escape restore, line-wise caret movement (Up/Down to the nearest x on the adjacent line, Home/End to the caret line's ends), and the per-kind empty lifecycle. Hosts only forward input. The browser keeps a borderless content-editable surface with transparent glyphs for IME, clipboard, and accessibility, inserts Shift+Enter breaks and pasted clipboard text as plain text nodes, reads the surface back as plain text (text nodes, `<br>` breaks, and block boundaries; never markup), mirrors that value and caret into the session, and paints its own caret on the engine's caret line: one device pixel wide on whole device pixels (so its thickness never changes as it moves), solid while typing or moving and otherwise blinking on a 1.06 s cycle; native hosts forward committed characters and editing keys, and the session paints the caret as a label-rotated polyline in the drawing's own frame segment, blinking on the same cycle through `input_tick` and `input_wake_deadline_ms` and restarting solid on every edit or caret move. Either way the engine keeps painting both the label and the focus border, so edit entry cannot lift the text or shift the outline. Crosshair movement and unchanged-coordinate market-data updates do not invalidate drawing geometry. Pane add/remove/swap/move rebuilds pane membership because pane ownership itself changed; ordinary drawing drag updates one entry, and structural removal repairs the canonical vector's id-to-position map.

The browser text editor reads its resolved font, alignment, rotated anchor, line block (left and
top edges, widest-line advance, height, line height, and line count), and caret line and position
from ChartEngine::drawing_text_edit_layout through WASM. Its transparent content-editable element
supplies IME, selection, and clipboard input; it does not measure the text or derive a separate
baseline. The engine layout query uses the same text block and measurement functions as the
drawing frame.

Drawing text may span lines. Every entry path (drawing options, persistence import, the typing
session, and pasted text) normalizes `\r\n` and `\r` to `\n` and every other control character to
a space through the one public `aeris_charts_engine::normalize_drawing_text`, so saved
single-line text loads unchanged; a Rust host that edits drawing text outside the chart (a
settings dialog) calls that function rather than keeping its own copy. One shared line layout
(`drawings/text_block.rs`) serves standalone Text, box annotations, line labels, and price-label
bubbles: lines are 1.2em apart, the block is as wide as its widest line, each line takes the
label's horizontal alignment at the anchor, and a top-aligned block grows upward from its one-line
slot, a bottom-aligned block grows downward from it, and a middle-aligned block stays centered; a rotated label stacks its lines along the label's normal. Frame construction emits one text primitive per line in order, and the focus border,
container box, hit area, middle-slot stroke cutout, caret, and painted selection all use the
same block. Layout reads at most 257 lines, one more than the 256-byte typing cap allows.

The engine-owned crosshair overlay can paint the same configurable hover marker for every visible line, area, baseline, and line-shaped indicator output at the snapped logical index. Markers ship disabled and hosts opt in per series or indicator output; when enabled, marker coordinates, per-series colors, borders, pane ownership, and scale conversion are resolved before the shared frame reaches any backend. Crosshair and drawing magnets share one pixel-space candidate path: candle, bar, and footprint series expose their rendered OHLC fields, while line, area, histogram, baseline, and other scalar projections expose only the close/value they paint, so hidden storage columns cannot attract an anchor. Every line kind (trend, ray, extended, horizontal, horizontal ray, and vertical lines) carries its label the same way: the label runs along the line in the line's ink unless `text_color` is set, and a middle-aligned label opens a measured gap in the stroke, as a level label centered on a Fibonacci or time level does in its level line. An empty selected line (not hover alone) emits a low-opacity, borderless `+ Add text` run at its configured line-relative slot; the engine owns its measured hit box, exact caret anchor, and middle-slot stroke gap, and the shared typing session above owns the edit itself. Clicking either this affordance or existing line text enters inline editing, and leaving an empty line edit preserves the drawing. Bar-slot highlights and tooltip guides resolve their default tint from the current chart surface, using a light lift on dark surfaces and a dark tint on light surfaces; overlay price-scale text follows the current layout foreground. Explicit host colors remain authoritative, while implicit colors retokenize with chart options. Chrome that stands for a bar itself — the built-in live price line, its last-value axis chip, and the crosshair marker — follows one shared bar-color resolution. The built-in live price line is one canonical series feature: its default `partial` extent starts at the tracked bar/value and reaches the pane's right edge, while `full` is an explicit per-series option. Both extents use the same source, color, width, and solid/dotted/dashed line-style state, so ordinary series and engine indicator outputs cannot drift in thickness or dash semantics. Explicit user-created horizontal price-line objects remain full-width independent chart objects. For candlesticks that resolution walks the parts in paint order, body then border then wick, skipping any part that is transparent or switched off, so a hollow candle (a transparent body over a visible border frame, industry-standard) keeps its bullish or bearish color instead of resolving to an invisible fill. Bar presentation remains engine-owned as well: OHLC bars keep one vertical high/low body and independently gate the open and close ticks, so setting both visibility flags false produces an explicit high-low bar without a host-side geometry fork. Thin bars keep a one-pixel stroke at every zoom; with thin bars off the stroke follows the bar spacing but grows at most one CSS pixel past its width at the configured (unzoomed) bar spacing and never beyond 3 CSS pixels, while tick length keeps following the zoom.

The engine retains semantic pane layers and their ordered primitive/point ranges, then assembles the same canonical `ChartFrame` contract from clean and rebuilt layers. The retained boundaries are underlay/grid, individual series, per-drawing segments plus a trailing creation-preview block, pane chrome, transient trading risk/reward preview regions, financial-action lines/controls (trading and alerts), and overlay. Frame assembly is the single pane-local ordering owner: grid/background → idle indicators → idle drawings → ordinary price series → active objects (dragging/editing → hovered → selected, series before drawings within a tier, previews trailing active) → chrome → trading regions → trading/alerts → overlay → top. Indicator outputs move as one visual group with internal ordering preserved (bindings own grouping, never series type or title); explicit `set_series_order` overrides default idle series grouping while idle drawings stay below price series and indicator-only panes keep stable internal order. Axes, crosshair, and financial-action controls keep their protected layers above all chart content; active chart content stays clipped to its owning pane. No public z-index API or renderer-specific policy exists. Preview regions sit above chart content with financially actionable lines, alert indicators, and exact control hit zones above them and below crosshair transients. A series' live-price cluster stays filled while its value is live, and is outlined — chart-surface fill, semantic color as an inside border and text — once the series' final bar scrolls out of view, so a stale value never reads as the current one. Colliding series clusters are spaced by the overlap pass using each cluster's full height rather than restyled. Every other boxed price-axis tag is then resolved in one pass by priority: positions, then working orders and stop-limit stops, then alerts, then price-line and drawing tags. Each tag keeps its price coordinate when that slot is free and otherwise takes the nearest free vertical slot around the clusters and every higher-priority tag on the same axis, so neighbouring orders, a position and an order on one price, or an alert at the live price stack instead of covering each other. Placement starts from each tag's price coordinate every frame, so it returns when the obstruction clears. When a pane has no free slot, a financial-action tag stays on its exact price while a price-line or drawing tag is omitted until space returns. Tags paint in reverse priority with the series clusters last, so a more important tag is on top whenever a full pane forces overlap. A price tick whose text would show through or beside a tag drops its text but keeps its measured advance, so tag movement never changes the negotiated axis width. Otherwise-solid trading tags whose exact price meets the primary cluster's raw axis region are outlined. Confirmed orders never manufacture persistent risk/reward fills. Positions and orders use a 304 CSS-pixel bounded marker beside the price scale. Each order and position rule extends by default from the pane's left edge to the marker end and passes beneath the opaque marker. The trading style's `extend_lines_left` switch (default on) can instead start every order, position, stop-limit trigger, host trigger, and protection-preview rule at its line's leftmost control (the drag tag, the `TP`/`SL` buttons, or the marker), and hit testing ignores the undrawn span to its left through the same `trading_order_line_start`/`trading_position_line_start` geometry. Working entries and positions expose separate compact `TP` and `SL` drag handles immediately before the marker for each missing protection; their visible rule is a readout, not an implicit protection handle. Keyboard adjustment of a working entry has no handle to aim at, so the protection it creates takes its role from the side of the entry it moves to (toward profit is `TP`, toward loss `SL`); pointer drags from the dedicated handles keep their fixed role. Confirmed TP/SL order rules remain directly draggable at line tolerance, while every dedicated action and close cell retains its larger control-height target. Each marker is one compact control: marker text uses the layout font (12px in a 20px control at the canonical 12px font), and the body is a solid rectangle with a 2 CSS px corner in the object's semantic color. Inside it a solid quantity cell, a hollow value cell (P&L or order type), and an integrated close/cancel cell sit edge to edge. The value cell is cut out of the body onto the chart surface, leaving one-device-pixel rails of the line color above and below it, so the marker reads as one color from the line to the price tag. Solid cells carry the style's `label` text color at a strong weight (or the strong side token on a subtle resting limit); P&L text takes `profit` or `risk` by its sign; ordinary order types take the layout text color, while resting buy/sell limit and stop-limit names use the same strong side token as their quantity and close icon. Quantity and value cells fit their measured text, and the value cell keeps a floor width so a ticking P&L does not move the close cell under the pointer. The close icon is drawn in the `label` color (the strong side token on a subtle resting limit) on the solid close cell as two anti-aliased `Polyline` diagonal strokes from the trading layer's own point pool rather than a rotated font glyph, skewed filled bars, or triangles with cap discs: a host `font_family` is not guaranteed to carry a suitable symbol, and `Polyline` is the one stroke primitive every executor antialiases identically. Protection role takes precedence over broker side and kind: TP takes the `take_profit` token and SL the `stop_loss` token, by default `--accent` and `--text-negative`. Ordinary buy orders and long positions use `buy` (`--accent`), while sell orders and short positions use `sell` (`--text-negative`). Resting working limit and stop-limit orders instead use the painted theme's `--accent-subtle` or `--negative-subtle` for their marker body, value-cell rails, line, endpoint, and trigger line, while their quantity and close text/icons retain the strong side token; rejected, pending, filled, and protection orders keep their own semantic solid color. Like buy/sell stops, resting limit price-axis tags use the chart surface as an uncolored knockout, with strong side-colored text and outline, never a subtle-tinted fill. P&L text uses the `--positive`/`--negative` gain/loss tokens (`profit`/`risk`). Rejected, cancelled, and expired markers use the rejected color, while pending broker operations use the pending color. A price tag is solid only once its order is actually filled — a resting order stays outlined, so a working intention never reads as an executed one. The marker body, its hollow cut, and the `TP`/`SL` buttons all derive from one rect snapped to whole device pixels, and the rails and button borders use the engine's 1 CSS px border projection snapped like a browser border (every executor — WebGPU, GPUI, and the shared Canvas2D executor behind browser Canvas2D and native CPU output — paints `RoundRect` borders inside the rect, never centred across its edge). The `TP`/`SL` buttons are separate hollow chips on the chart surface with that border and their text in their protection token. Only buttons react to the pointer: the close cell lightens toward white on hover and darkens on press in its own solid color (a subtle limit instead tints its close cell toward the strong side color), and the protection buttons tint toward their token; the quantity and value cells are readouts and keep their resting paint under hover and press. The close cell answers hits across the control's full height rather than the line tolerance. `ChartEngine::trading_cursor_at` is the one grab/pointer affordance every host uses: a draggable line reads as draggable exactly when a drag would start there, while the close cell and the `TP`/`SL` protection buttons read as buttons with the click cursor even though a protection button also accepts a press-and-drag. Those fills stay OPAQUE: a control sits on top of its own marker line, and a translucent fill would let that line read through the button the pointer is on. For the same reason the engine suppresses the crosshair lines while the pointer is over a trading control — the control is not a price to read. Action tooltips are host-timed: the engine owns no clock, so it reveals one only once the host arms it after a hover dwell, and a changed hover disarms it. Sweeping across stacked markers therefore never flashes a tooltip per marker. An action tooltip is chart chrome rather than part of the object it describes: it takes the painted theme's floating-layer tokens, never the order's buy/sell color, so it reads identically on every line and in both themes. Every chart tooltip (action tooltips, the Delta Tooltip, the Info Line statistics card, the DOM bar-inspector tooltip, and the DOM general tooltip) is one floating layer that matches the platform tooltip: one box filled with `--surface-secondary` inside a single 1px `--border-secondary` edge, `--text-default` text and `--text-secondary` secondary text, with the border and secondary text projected over that fill and no inner highlight edge or shadow. `ChartEngine::popover_tokens` resolves them for the painted theme, and the DOM tooltips read the same choice through `chart_impl.popover_palette()` each time they show, so a theme change or style reset never leaves a tooltip on the other theme's colors. Crosshair labels use `--button-inverse-bg` in light and `--active-bg` in dark, whichever theme the tooltips follow. Because `RoundRect` borders paint inside the box, every bordered chrome box (action tooltips, annotation chips, the Delta Tooltip and its delta band) snaps each edge independently to whole device pixels through the frame's one `DeviceBox` rule; a fractional edge would smear the one-pixel border across two rows on some sides only. The delta band fills only the rows inside the Delta Tooltip's border, which grows with the pixel ratio, so the band never covers the border or spills past the tooltip edge. The browser's DOM bar-inspector tooltip applies the same rule by translating to device-pixel-snapped coordinates against its containing block instead of a `-50%` translate. Confirmed TP and SL orders remain ordinary host-authoritative order markers with quantity and projected P&L, endpoint nodes, and action tooltips. Trading, alerts, and axis labels share the canonical pane price transforms; WebGPU, Canvas2D, GPUI, screenshots, and native/headless consumers receive no separate financial-action geometry. Retention never gives a backend permission to change ordering or semantics. Host/plugin primitive callbacks use the canonical frame but conservatively rebuild the affected pane stream because their output is not engine-owned. Incremental frames are tested against forced clean rebuilds across data, interaction, scale, drawing, theme, and resize mutations.

Positions and orders share one engine paint order (`trading_paint_items`): orders, then positions, each in snapshot order (so a live position stays readable over a stop or target on its price), with the promoted object — the one being dragged, else pressed, else hovered — moved to the top. Frame construction paints in that order and `trading_hit_at` walks it topmost-first, but every overlapping object competes instead of the first found winning: a drawn marker box (chip cell, close, `TP`/`SL` button, annotation) beats a bare line passing through it, an object a press can act on beats a static one (a working entry's own line or a position line), then the nearer line wins, and remaining ties go to the object on top. A stop or target placed on its entry's price is therefore the line the pointer hovers, paints above the entry, and drags, while hover promotion keeps whichever coincident object is under the pointer on top and stable.

Trading interaction is one engine-owned state machine: idle, hovering, dragging through a local preview, or awaiting a host answer while holding that change's rollback. These states are mutually exclusive. Bounded hover and pressed hits are retained separately as visual feedback, so actionable buttons continue to respond while the semantic state is awaiting confirmation without those visuals becoming broker state. A working entry or position starts protection creation only from its dedicated missing-role `TP` or `SL` handle. The chosen role stays fixed for the drag, and validity is checked against the entry side on release (buy/long: lower SL and higher TP; sell/short: higher SL and lower TP); the engine emits `create_stop_loss` or `create_take_profit` and leaves identity assignment and the authoritative child order to the host. Limit and market entries share this behavior, including filled market entries. Once supplied by the host, an SL or TP is an ordinary protection order whose role stays fixed even when dragged across its entry; its modify intent preserves the authoritative kind and stop-limit trigger price. Pointer movement changes only the local preview; release applies an existing-order move or emits a protection creation intent and holds the appropriate rollback until the host answers. A position or entry that already carries one protection omits that role's handle, and one carrying both exposes neither. Escape discards a live drag. Rejecting an emitted intent runs its rollback — reinserting a closed order or position, moving a modified order back, or doing nothing for an unmaterialized protection request — while acceptance releases it and the host's snapshot remains the last word. The vertical entry-to-preview connector exists only during the active placement transaction. Host acknowledgement clears the group visual, so confirmed entry, TP, and SL objects never leave persistent connector chrome behind.

Trading quantity cells show the order's remaining quantity as a plain decimal (a partial fill reads `5`, never `7/12`) and use the host's canonical text measurement plus bounded horizontal padding, so the visible cell and close-control hit geometry respond to the formatted quantity without a fixed empty allotment. Every trading control's text (TP/SL buttons, quantity, P&L or order type, annotations, and tooltips) is optically centered in its box rather than left on the `Prim::Text` em-box middle, which sits capitals and figures visibly high in a padded control. The host supplies one `TextCapMetrics` value (the offset from the `Prim::Text` middle anchor to the cap-ink center, and the cap height) through `ChartEngine::set_text_cap_center`: the browser host measures a capital's ink against Canvas2D's `middle` baseline, which is the em-box middle that `Prim::Text` uses, and the GPUI host installs `text_cap_centerer`, which derives both from the font's ascent, descent, and cap height. `trading_text_box` then resolves every control's rows in device pixels: the cap ink spans a whole number of rows, the box takes equal padding rows above and below it (so its height may differ from the nominal 20 px by one device row to keep that parity), and the baseline lands on a whole device row, so top and bottom padding are pixel-equal at every device pixel ratio. Every cell of a marker shares that one result so adjacent readouts keep one baseline. A host without the metric keeps the geometric center.

Panes expose opaque, monotonic chart-local identities at the browser boundary. A live pane or
price-scale handle resolves its current index after moves or swaps; removal permanently invalidates
that handle, so later index reuse cannot retarget it to another pane or scale. Persistence uses a
separate stable pane identity and intentionally issues fresh live IDs during restore.

The ordered frame contract contains pane backgrounds and grids, idle indicator geometry, idle drawings, ordinary series geometry, active series/drawings/previews, custom-series contributions spliced at their paint marks, pane chrome, trading regions, trading/alerts, crosshair overlays, axes, labels, and text, plus per-series and per-drawing segment ranges for retained backend groups. `series_order`/`drawings` stay the stable saved orders; the frame derives the effective paint order without rewriting them, and series/drawing hit tests tie-break on stable order so promotion cannot oscillate hover. Backends preserve ordering, clipping, blending, and coordinate conversion. A backend may batch compatible adjacent primitives only when visible output is unchanged.
General-domain panes additionally carry a device-pixel plot scissor and the contiguous
range of general marks, references, labels and interaction ink inside `main` to which
it applies. The scissor extends `GENERAL_PLOT_OVERFLOW` (6 px) past the plot, clamped to the pane
height, and the pane scissor widens to contain it, so markers and strokes on a domain edge stay
whole while panned or zoomed marks stay off axis labels. Canvas2D, WebGPU, GPUI and native use that shared range and scissor;
financial panes retain the original pane clip, while pane underlay/chrome and the
unscissored axis layer remain visible outside the general plot. Exact and nearest
general hits reject positions outside the same plot bounds before testing any mark.

Trend-line labels are owned by the trend-line feature rather than by `DrawingKind::Text`: the
engine owns their text state, dedicated hover affordance and hit region, edit-session identity,
segment-local transform, and middle-stroke cutout. New trend labels default to the top-right slot;
their 3×3 slots resolve along and perpendicular to the actual segment. The direction is normalized
into the readable half-plane, including a
deterministic vertical orientation, so endpoint crossing preserves visual left/right and never
turns glyphs upside down. Top and bottom slots clear the stroke by half of one 1.2em line box
plus the text padding, and further lines stack away from the stroke. Pointer hits are inverse-transformed into the measured local text
rectangle. An unset trend-label text color follows the drawing stroke dynamically; an explicit text
color remains independent. Empty labels use that same resolved RGB at reduced alpha for
`+ Add text`; entering or
leaving the dedicated trend-label editor never converts or deletes the trend line. Middle labels
split the stroke in segment-parameter space using measured advance plus padding. Selection reserves the
prompt advance; editing starts with a compact one-em caret opening and expands from shaped text
advance as the user types. Top and bottom slots never cut the stroke. The browser uses a fully
transparent borderless editing surface (including native caret and IME composition paint) plus one
explicit colored caret at the engine's exact anchor and angle, leaving the frame as the sole glyph
owner. Its selection pseudo-element is transparent as well, preventing browser selection/IME paint
from leaking theme-colored duplicate glyphs during live transforms.
Standalone Text retains its separate create/remove lifecycle and explicit toolbar text input.

Segment-following text is an explicit `RotatedText` frame primitive carrying the final aligned
anchor, clockwise angle, font, weight, italics, size, color, and text; no executor reconstructs
trend geometry or silently ignores the angle. Canvas2D translates and rotates around the anchor
before `fillText`; WebGPU sends only rotated runs through a dedicated vertex pipeline that rotates
and bilinearly reconstructs premultiplied coverage from the cached glyph-atlas quad while
preserving the ordinary-text instance/shader contract;
tiny-skia resamples a local glyph-coverage raster around the same pivot; GPUI uses its transformed
monochrome-sprite path backed by its atlas. Browser and GPUI caches key glyph-dependent inputs and
subpixel phase but deliberately exclude angle, so endpoint motion reuses glyph coverage. Their
fixed-capacity/LRU or atlas budgets bound retained entries, and font, DPR, device, or atlas-generation
invalidation drops stale resources. The browser text-run cache holds 2,048 runs, about what the
1024² label atlas packs, so a dense footprint frame (several hundred distinct cell numbers) stays
resident while panning instead of re-rasterizing every run each frame.
Footprint cell numbers that shrink to fit dense rows step in half-CSS-pixel font sizes, so row
heights that drift with autoscale during a pan keep the same runs instead of making every number a
new raster each frame.
The rasterizer canvas uses the atlas's own coordinates: each newly rasterized browser text run is
drawn, clipped to its slot, at that slot's position, and after lowering the frame uploads one
GPU-side `copyExternalImageToTexture` per atlas shelf it touched (straight alpha into the sRGB
atlas). There is no `getImageData` readback and no per-run canvas resize or copy, so a burst of new
runs, or a crosshair price label that changes every pointer move, never stalls the frame.
When the atlas packs past seven eighths of its rows, or a frame overflowed it, the next frame first
compacts it: the chart's cached runs, most recently used first, are copied on the GPU into a fresh
layout capped at five eighths of the atlas, and the cache keeps their new slots. Runs that no longer
fit are dropped and rasterize again only if they reappear. A dense pan therefore neither
re-rasterizes its whole visible text nor overflows mid-frame into the Canvas2D fallback. Other
charts sharing the atlas see the epoch change and re-rasterize their runs, as after a reset.
Browser text measurement crosses into JavaScript only on a miss: canvas `measureText` widths
(keyed by font and text, 1,024 entries per generation) and text-run ink metrics (keyed by font,
alignment, and text, sized like the run cache) sit in two-generation memos, so labels that repeat every frame stay
resident while a churning crosshair price ages out without per-entry bookkeeping.
A `document.fonts` (or worker `self.fonts`) `loadingdone` event clears both memos, the text-run
cache, and the engine's drawing text measurements, bumps the WebGPU atlas epoch, and relayouts, so
axis widths and labels measured against a fallback face re-measure once the web font arrives.
The browser Canvas2D target tracks the context state it last set (fill, stroke, line width, dash,
font, alignment, baseline, join/cap) and skips redundant setters; `restore` and rotated text reset
that knowledge because the context state they return to was not tracked. The package's plugin
canvas is cleared only while it holds pixels from an earlier canvas-primitive pass.
The browser WebGPU presentation surface uses premultiplied alpha, and the chart background clear
premultiplies its configured color so translucent backgrounds composite with the same host surface
as Canvas2D. A non-empty text run that cannot enter the WebGPU atlas, including an oversized run or
an unavailable text rasterizer, routes the complete ordered frame through the warm Canvas2D pane
for that presentation. The failed GPU group is rebuilt on the next frame, allowing WebGPU to resume
after the run is removed; no executor silently omits its glyphs.
GPUI's rotated sprite uses the same measured middle baseline as ordinary GPUI text. The SVG
rasterizer resolves the requested CSS font family independently of GPUI's text shaper, so a missing
family may produce different glyph shapes or advances even though the baseline aligns.

One-click bracket placement crosses the drawing/trading boundary only through an explicit engine command. A host passes a Long/Short Position drawing identity plus its own quantity; the engine reads the drawing's semantic entry, target, stop, pane, and price scale, snaps all prices to instrument ticks, and emits one atomic `place_bracket_order` intent. It creates no speculative order or position. The broker host owns submission, venue-specific entry interpretation, generated order/bracket/OCO identities, acceptance or rejection, and the authoritative snapshot that materializes the resulting lines. The web demo's quantity input and intent handler are an example host, not account-sizing or broker policy inside Aeris.

Long/Short Position creation, body movement, and entry/target/stop handle drags resolve prices to
the instrument `tick_size`, falling back to the bound price scale's display `min_move`. The engine
converts the original `f64` pointer coordinates directly to price before rounding to ticks, so
ticks smaller than one device pixel remain reachable. Horizontal creation and entry/extent handles
use the vertical crosshair's shared time-slot resolver, including its visible-range and hidden-series
rules. Body movement applies the difference between the pointer's starting and current crosshair
slots to every anchor, preserving width and grab offset while holding between slot changes. Future
empty slots remain editable unless an explicit data-time constraint applies. Square position controls
emit one opaque, theme-filled `RoundRect` with rounded corners and a device-snapped inside border;
all executors receive that same fill and border geometry.

Position statistics are engine-owned pane chrome: target/stop distance, percentage, price ticks,
projected account Amount, and a two-line Open/Closed P&L, Qty, and risk/reward block. They paint
only for the primary-selected position (including right after placement); idle positions keep their
zones, run overlay, and Y-axis price tags without statistics. Because the labels live in the
retained chrome layer, a primary-selection change that involves a position invalidates chrome
during frame-input sync, so every selection path (input controller, host API, restore) refreshes
them without per-call invalidation. Persisted,
validated drawing options `position_account_size` (default 1,000) and `position_risk_percent`
(default 25) define a hypothetical risk budget. Qty divides that budget by stop distance and the
instrument point value; quantity display uses instrument precision (default three decimals).
These estimates do not submit orders or change host-authoritative broker quantities. Closed P&L
uses the same first-boundary, stop-first-on-ambiguous-OHLC run resolver as the progress overlay;
open/unfilled/future drawings use the right-edge or latest available close. Zero-risk or unavailable
values render as an em dash. Statistics emit opaque rounded containers with one device-snapped
inside border. Border black/white is selected by maximum sRGB contrast against the canvas;
text contrast is resolved against the opaque container. Every executor consumes those same shapes.

Measuring tools are catalog entries rather than a separate subsystem. Price range, date range,
and date-and-price range are two-anchor `ClickAnchors` tools, so their statistics read whole bars
and ticks like every other drawing. Snapping is not a per-tool flag: every catalog tool except
screen-pinned anchored text resolves x to the crosshair's time slot and price to the instrument
tick (falling back to the bound scale's `min_move`) during creation, anchor and rectangle-handle
drags, and body moves, so drawings step bar by bar horizontally and tick by tick vertically. Body
moves apply one whole-bar delta to every anchor and land each price on a tick (freehand strokes
keep their exact shape), the magnet's chosen bar and OHLC price win over the slot, and
Shift-straightening runs after the snap so its exact angle or square holds. Keyboard nudges step
one bar (ten with Shift) horizontally and pixels vertically, but at least one tick. Every catalog tool defaults to a 1 px line except the 4 px brush and the 22 px highlighter.
Placement tools are one-shot and disarm after a commit; freehand tools (brush, highlighter) stay
armed so strokes follow one another until Escape or a secondary click disarms them. A secondary
click with an armed tool only disarms it and queues no context menu, and the browser package
reports every engine-side disarm to its drawing-tool listeners. The shared resolved geometry gives them one
oriented `Measure` body (start → end) that both hit testing (the measured area is the drag surface)
and frame lowering consume. Lowering emits a translucent device-snapped `Rect` area, crisp `HLine`
price-level or `VLine` time-boundary rules, crisp arrow shafts through the area center with an
open-chevron `Polyline` tip on the shaft's exact pixel center, and the shared opaque, borderless statistics
label beyond the end level (below the area for the date tool). Labels show the signed price change,
percentage, and ticks, and the signed bar count with elapsed time from the time axis's canonical or
display-projected timestamps; elapsed time is omitted where no timestamp exists. Rising or forward
measurements use the drawing color and falling or backward ones the market-down token, which also
colors the active axis tags. Because elapsed time can change without any coordinate change (a bar
arriving in a projected slot, a projection change), frame preparation invalidates the drawing layer
when the timestamp-union generation or a projection revision changes and a measuring tool or
measure exists. Viewport culling reserves the label's reach beyond the area so a visible label is
never culled with an off-screen area.

The Shift-click quick measure is transient state owned by the `DrawingController`: a
date-and-price range bound to the pressed pane's default price scale. A live measure consumes the
next pane press before object hit tests (freezing a following measure, dismissing a frozen one);
otherwise the engine input controller starts it from a Shift press after trading, alert,
armed-tool, drawing-drag, and Delta Tooltip arbitration declines the press. The end anchor follows pointer
movement with or without a held button, clamped into the pane; a release beyond the shared 5 px
click slop freezes a press-drag measure, while a click leaves it following until the next press.
Arming a tool, Escape (`cancel_drawing_tool`), host cancellation, and persistence restore clear it.
It is painted after creation previews in the trailing drawing preview block, keeps the crosshair
visible and its cursor while following, rebases with drawing logicals, and never enters drawings,
history, sync, or persistence. Browser and GPUI adapters forward normalized input to that
controller, so all hosts share one measuring state machine.

## Plugins and host extensions

User-defined custom series and primitives remain explicit host boundaries. The engine owns their identity, layout participation, hit-test context, autoscale contribution, and built-in chrome integration. A host may execute an arbitrary user callback, then records the values the engine needs for the next canonical frame. The official plugin implementations above do not use that callback path.

Extensions must not receive unrestricted engine internals or create a second scene graph. Add extension surfaces only for current consumers with a stable semantic need.

Browser pane and series primitive `text_views` lower into ordered `Prim::Text` commands in each
owning pane's top layer. The shared pane scissor clips them before the axis layer, and Canvas2D,
WebGPU, GPUI, and native executors consume the same font, color, baseline-adjusted anchor, and
paint order. The transparent browser overlay is reserved for input and DOM effects.

Disposal invokes every registered extension teardown exactly once; one failing JavaScript cleanup hook cannot prevent the remaining hooks from running. The WASM chart releases its retained resources synchronously; the browser frees its wasm-bindgen wrapper in the next microtask, after any device-loss or frame callback borrow unwinds.

Extension rendering is host-timed, non-reentrant with chart mutation, and error-contained at the
host boundary. Extension runtime objects and callbacks are never persisted by the engine; hosts own
their configuration and restoration. The current custom-series and primitive APIs are experimental,
not a second plugin framework.

The browser package's official-feature modules are thin lifecycle and platform adapters over these
engine owners. They normalize public data/options, translate pointer or keyboard events, decode
browser images, and create optional DOM chrome; they do not simulate financial geometry. Tooltip
guides/value lookup, accessibility focus geometry, drawings, bands, price lines, overlay
labels, image placement, and every specialized series frame are constructed in Rust. The engine and
its browser/native hosts do not inject product attribution or branding into chart surfaces. Feature
handles release their engine primitive
plus any host subscription,
timer, or DOM node exactly once; none of that runtime state enters engine persistence.

The engine input controller owns the crosshair-action chip as a press target: hovering it resolves the pointer cursor, its press prevents chart pan and selection underneath, and an unmoved release within the hit area emits the shared action request. Pointer cancellation discards the pending press. The GPUI demo shows the request's pane and price in its status line.

Interactive chart objects own pointer feedback: the shared frame suppresses the complete visual crosshair (lines, markers, and axis labels) while any trading object or drawing is hovered or dragged. Placing a drawing (an armed tool, a pending multi-point creation, or a freehand brush stroke) and a following Shift-click measure are the exceptions: they read the pointer through the crosshair, so the crosshair stays visible even over other objects. The engine retains the crosshair position for snapping and host callbacks, while each host continues to show the object's pointer, click, grab, or drag cursor. When the newest pointer sample is a touch and a drawing is being placed, the shared frame paints the crosshair as a touch reticle: the theme primary colors its lines and axis tags, and a primary dot with a canvas-colored ring marks the snapped point the anchor lands on. A change of input device invalidates the overlay and axis layers so every executor repaints the same reticle. A finger has no hover, so touch placement never commits under the finger: arming a non-freehand tool on touch shows the reticle at once (at the previous crosshair position, else the tool pane's center), a drag only aims the reticle by the finger's delta with the pending preview following it, and a tap commits the next anchor at the reticle; a double-tap finishes an open-ended sequence there. The reticle is placement state, not hover, so it survives the release and the pointer leaving until the tool completes or disarms, and a dormant long-press tracking session never intercepts a touch while a tool is armed. Freehand tools keep direct press-drag capture on touch: the stroke itself is the cursor.

## Performance contract

Performance comes from avoiding work:

1. Recompute only invalidated state.
2. Keep hot data columnar and transfers bounded.
3. Reuse GPU, text, image, and geometry resources.
4. Conflate replaceable frame requests while preserving the newest state.
5. Keep rendering and input queues bounded.
6. Measure release builds before changing algorithms or adding caches.

Large-history geometry and hit testing are bounded by physical viewport density plus hierarchy-boundary refinement rather than visible source-row count. The hierarchy is a compact canonical-data auxiliary index, not a renderer cache: GPUI, WebGPU, Canvas2D, native rendering, retained rebuilds, and forced clean rebuilds all consume the same selected geometry. Native evidence records selected level, summary-node operations, raw boundary rows, and candidate rows; browser evidence records the resulting frame CPU, backend work, allocations, and upload bytes without exposing LOD controls through the public chart API.

Drawing work is independently bounded before frame emission. Charts with at most twenty drawings use the direct stable z-ordered render path to avoid index overhead. Larger charts scan only the hovered pane's compact bounds entries, use semantic-domain rejection before coordinate work, preserve canonical pane stable z-order in the candidate list, and run exact per-tool hit tests only for pointer candidates. Retained per-drawing segments reassemble idle-below / active-above without rebuilding geometry on promotion; hit tests stay on stable order so promotion cannot oscillate hover. This intentionally small local structure has no spatial-tree dependency: its cheap bounds pass is linear in drawings owned by the pane; text extents are measured once per semantic/font generation; and coordinate conversion, brush traversal, primitive emission, and precise hit testing follow the candidate count. Pathological complete overlap therefore remains an explicit linear candidate worst case. Cache memory is bounded by live drawing entries, retained path-point capacity, pane membership, and one reusable candidate scratch vector; removal releases the entry and no historical geometry is retained.

Trading state is capped at 4,096 live positions, orders, and executions per chart, and pending intent delivery is capped at 256 entries. Expected terminal workloads (10, 50, 100, and 500 trading objects) use a direct topmost-first pane scan for hits and one retained trading rebuild per semantic/preview mutation; unchanged frames reuse both trading layers. This deliberately avoids a spatial tree until measurements justify one. Engine memory telemetry includes trading vector, intent-queue, and retained string capacity.

Trading price projection bounds off-viewport coordinates to one pane height beyond each edge before integer frame encoding. The pane scissor hides those lines, while connected trading geometry remains bounded and can reappear when the viewport returns to its price. This prevents a saturated `i32::MIN` line center from overflowing a GPUI stroke at higher pixel ratios.

Track CPU frame time, GPU time where available, draw calls, dropped and presented frames, memory, ring overruns, interaction latency, and steady-state allocation. Device loss or unavailable WebGPU must fail over without losing headless chart state.

Each browser chart owns reusable WebGPU vertex buffers for its retained semantic draw groups. Buffers grow geometrically to a high-water capacity, upload only when the corresponding group revision changes, never shrink during the chart lifetime, and are released with the chart's GPU state. The public last-frame telemetry also reports buffer allocations, buffer writes, uploaded bytes, and retained-layer rebuild counts so stable and localized-update behavior is directly testable.

The shared text atlas treats one render as a transaction: slots referenced or inserted in the current frame cannot be recycled until that frame completes. Atlas pressure after the frame has accepted text defers the reset to the next frame; the browser renders the pressured frame through Canvas2D rather than submit stale UVs. A reset increments the atlas epoch, invalidating retained textured groups and text-cache entries before the next WebGPU submission. A visible text run that cannot enter the atlas at all (larger than the atlas, or unmeasurable) marks only the retained group that holds it. While that group's source revision is unchanged, later frames go straight to Canvas2D without WebGPU tessellation; every other retained group keeps its geometry, so the first WebGPU frame after the run changes or disappears rebuilds only what changed.

Browser WebGPU shares one page-wide adapter/device/queue and atlas while retaining per-chart surfaces. Device loss is therefore a shared generation event, not ownership of the chart that first created the device: every live chart listener wakes and falls back, while disposed charts have no listener. Headless chart data is preserved through fallback. Browser fixtures exercise separate financial/general charts and a two-pane combined chart through WebGPU loss, then verify Canvas2D export, data updates, topology and general hits.

The browser package's default `auto` backend prefers WebGPU but keeps Canvas2D available when the browser exposes no usable adapter; `navigator.gpu` alone is not proof of adapter availability. A failed adapter request is cached for that page session so independently mounted charts and viewport remounts do not repeatedly probe an unavailable adapter. Device-initialization failures remain retryable, explicit fallback-adapter diagnostics are isolated from the ordinary adapter result, and a reload permits a new adapter probe after browser or driver settings change. The General dashboard reports the actual backend and fallback reason rather than rejecting charts when WebGPU is unavailable.

Chart construction accepts an explicit first-pane horizontal domain. The engine creates either the
compatible financial pane plus primary candlestick series or one preserved general pane with no
financial series; browser hosts do not add a temporary financial pane and remove it afterward.
Rejected construction removes the canvases installed by that attempt before control returns to the
caller. The engine retains one layout slot at all times. Explicit removal of an empty preserved final
pane retires its stable and persistence identities, releases its general-domain/axis state, and installs
a fresh unpreserved financial-time pane in the same slot. The removed handle therefore stales normally,
and declarative cleanup never needs a temporary keeper pane.

## Evidence benchmark subsystem

`benchmarks/` is development and release evidence infrastructure outside every production crate and the published package. Its single Node entry point builds the actual release package, drives the public browser API through the existing Playwright demo host, generates deterministic versioned OHLCV data, validates versioned JSON results, compares explicit baselines, applies centralized budgets, and emits human- and website-readable artifacts. The browser page is served by `examples/web_demo/test_server.mjs` only for automation; it is not part of the npm package.

The subsystem reuses `chart_api.frame_stats()` for bounded CPU, real capability-detected WebGPU timestamp, draw, presentation, dropped-frame, ring-overrun, and WASM-linear-memory observations. It does not add production instrumentation, dependencies, imports, feature flags, logging, or runtime branches. Browser page/heap memory is labeled as whole-page memory, and unsupported presentation or GPU measurements remain unsupported rather than inferred.

Raw local results are ignored and CI results are artifacts. Public summaries and committed release baselines require a clean `release` profile result classified as `official-benchmark-runner`; shared CI timings are smoke/trend evidence only. Scenario, dataset-generator, schema, and baseline versions preserve historical comparability.

Benchmark comparisons enforce only explicitly configured budgets. An empty policy is reported as `NO ENFORCED BUDGET`, and configured keys must match comparable metrics so a typo cannot silently disable a hard threshold. Publication requires the portable browser runtime/parity suite, including deterministic SwiftShader WebGPU/Canvas2D and tiny-skia/Canvas2D pixel comparisons. Reference fidelity reports, GPU measurements, and wall-clock evidence remain separate non-blocking results.

## Correctness and parity

Chart math must be deterministic for the same state, viewport, and device scale. Validate malformed data at the input boundary. Preserve whitespace rows, time ordering, logical ranges, primitive order, and explicit warm-up gaps.

OHLC ingestion preserves structurally valid numeric input rather than silently rewriting financial values. Impossible relationships are accepted for compatibility but counted in structured diagnostics alongside accepted, dropped, deduplicated, reordered, non-finite, and out-of-range rows. Invalid timestamps reject a direct transaction before value-row repair; accepted batches retain the existing value repair semantics. Clean ingestion returns no diagnostic object on the browser hot path. Predictable boundary failures carry stable error categories rather than relying on console text.

The generic `Workspace` engine type owns only split-tree topology, stable cell identities, ratios,
and bounded validation of a restored layout. Subscription caps, billing-tier vetoes, cumulative
split usage, storage, provider identity, and cell-age metering live in the browser grid host; the
shared engine has no commercial-policy or account knowledge.
Workspace divider mutations reject non-finite deltas without changing the layout, and splits
reject exhausted `u32` cell identities before mutation so browser handles remain addressable.

Changes to geometry, snapping, scales, interactions, or execution require the narrowest relevant combination of unit tests, frame-contract tests, golden images, draw-stream parity, replay stability, browser tests, and release performance evidence. A backend-specific screenshot alone is not proof of shared-engine correctness.

## Dependency direction

Lower layers never import a host API to bypass their boundary. The headless path is `aeris_charts_core` and `aeris_charts_indicators` into `aeris_charts_engine`, then `aeris_charts_render`; GPUI, WebGPU, native, and WASM/browser code sit at execution boundaries. Avoid new crates, traits, and feature flags unless they enforce a real current dependency or platform boundary. The one Cargo feature, `complete`, is the measured package-size split described under the TypeScript package.

## Repository documentation

Licensing lives in `LICENSE` (AGPL-3.0-only), `NOTICE` (copyright, dual-license terms, and AGPL section 7 additional terms), and `CONTRIBUTING.md` (contributor license agreement). `packages/charts` ships verbatim copies of `LICENSE` and `NOTICE`, and the pack smoke test rejects a stale `NOTICE`. Markdown documentation may live at the root or beside the component it explains when it has a durable repository purpose. Keep the root README focused on product orientation and contributor setup, and keep architectural ownership and data flow in this file. Do not commit transient work notes, generated reports, or duplicate documentation.

## Verification

The standard gates mirror CI:

```text
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy -p aeris_charts_wasm --target wasm32-unknown-unknown --locked -- -D warnings
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked --features aeris_charts_engine/complete -- -D warnings
cargo clippy -p aeris_charts_wasm --target wasm32-unknown-unknown --locked --features complete -- -D warnings
cargo test --workspace --locked --features aeris_charts_engine/complete
cargo run -p aeris_charts_native --example perf_gate --release

cd packages/charts
npm ci
npm run lint
npm run build
npm run typecheck
npm run check:api
npm run check:release-gates
npm run test:build-variant
npm run test:react-ssr
npm run test:pack
```

The release performance gate also measures a 100,000-visible-bar volume-profile refresh through frame construction and verifies that unchanged frames retain the calculation revision.

Its Target Q (`crates/aeris_charts_native/examples/perf_gate/indicator_live.rs`) covers live indicator updates through the real engine API for every `IndicatorKind` variant at default parameters, plus exponential Volume, derived price inputs, volume on its own timeline and a Rust custom study. Each case is attached alone to a 10,000-row and a 1,000,000-row history fed as a host does (source bar, then aligned and sparse volume bars) and timed over 1,000 tip appends and 1,000 tip replacements. Each binding's 1M-row p99 must stay within 0.5 ms. Its 1M-row p99 must also be at most 10× its 10k-row p99, with the 10k p99 floored at 0.01 ms for timer and cache noise, where a cost linear in history shows as about 100×. With every case attached together, the 1M-row p99 must stay within 4 ms and the same growth limit, and every output must equal a fresh engine loaded with the final data. The engine test `engine_live_updates_with_every_kind_attached_do_bounded_work_and_match_a_fresh_engine` checks the same bound by work counters: indicator rows read, including derived-input and aligned-volume rows rewritten, and output LOD nodes rewritten.

Target S times 40 release-build pie updates with 2,048 rows per dataset and 512 exiting plus 512 entering identities, including transition sampling and ordered-frame construction. Its p95 budget is 4 ms; the first measured run was 0.61 ms on the maintainer machine.

Target T times 40 release-build category reorder updates with 4,096 stable rows, two shared-axis Cartesian series (column and line), transition sampling and ordered-frame construction. Repeated updates interrupt the preceding motion. Its p95 budget is 12 ms; the first measured run was 7.63 ms on the maintainer machine.

GPUI scene construction is measured by `cargo run -p aeris_charts_render_gpui --example plan_bench --release`, which holds every fixture's p99 lowering time within 2 ms and the zoomed-out indicator fixture (`fixtures::dense_indicator_chart`: 4,000 visible candles, colored overlay volume, and five EMA lines) within 200,000 mesh vertices. The always-run test `crates/aeris_charts_render_gpui/tests/dense_chart.rs` checks the same fixture by counts: mesh vertices per line point and GPUI primitives submitted for its quads. `examples/gpui_dense_hover.rs` drives that fixture's crosshair in a real GPUI window and reports frame intervals and paint cost.

Run Playwright for browser behavior, rendering, interaction, packaging, or parity changes. Run GPUI parity and replay checks for GPUI executor changes. The Windows native GPUI CI job runs the official-window pixel-parity harness against tiny-skia and fails on a missing capture or any crisp-rect mismatch; the same harness enforces the crosshair icon image against native rendering with at most one channel value of blending-rounding difference. Linux CI selects GPUI's X11 compositor and Mesa's software EGL path under Xvfb, then captures the real 1× window pixels for crisp rectangles and filled meshes. Its filled-scene gate bounds the measured edge residual against tiny-skia while mesh tests verify a coverage ramp on AreaFill, BandFill, Triangle, and RoundRect. Changes to the icon source or masks also run `node examples/web_demo/build_crosshair_icon.mjs --check`.

The evidence harness has one entry point:

```text
node benchmarks/benchmark.mjs test
node benchmarks/benchmark.mjs smoke
node benchmarks/benchmark.mjs release
```

Tag publication requires the Rust, package, and portable Chromium/Firefox/WebKit jobs. Public
declaration and release-policy guards, V1 fixtures, Node import, and pack smoke are portable blocking
checks. Deterministic browser/backend pixel comparisons and the native/browser fixture are blocking
portable Chromium checks. CI distributes the unchanged portable browser suite across eight file
shards on separate Windows Server 2022 runners, pinned because the Windows Server 2025
`windows-latest` image stalls software-rendered Chromium; each test still executes its full
assertions and one fresh-worker retry and measured CI-specific browser timeouts absorb
shared-runner stalls.
The machine-sensitive
diagnostic steps run on the first shard only. Configured `perf_gate` budgets run strictly.
Reference-fidelity screenshots, GPU timings,
heap sampling, and wall-clock evidence stay in separate non-blocking diagnostic steps; approved hashes
are never changed merely to satisfy a different host.

Indicator multi-input validation is engine-owned: VWAP and VWAP-band bindings require a distinct
live scalar volume series, while missing volume remains the explicit unit-weight fallback. Financial
indicator bindings are also the visibility, removal, and chrome ownership unit. One engine operation
shows, hides, or removes every output in a binding, and the retained chart-wide indicator chrome
policy applies name labels, value labels, and price lines to current and later outputs. Indicator
price lines ship hidden and hosts opt in. A style reset to theme defaults reapplies the retained
policy, so the chart never draws chrome the policy has switched off. Hosts choose that policy and
render controls; they do not walk output series or predict output counts.
OHLCV resampling is an engine-owned dependency from a host-fed candlestick/bar series to a
host-created derived series. The host supplies disjoint UTC boundaries and an interval in seconds;
the engine restarts buckets at each boundary, excludes rows outside them, and refreshes the derived
bars and their indicator dependents after source corrections. Browser hosts configure the same
binding through WASM and may read its current aggregate rows. A separate histogram can supply
volume and receive derived volume, but the engine rejects a binding that would overwrite its own
volume input. Higher-timeframe candles and studies use ordinary series and indicator frame paths.
Price-kind built-in indicators join their source's pane and price scale, inheriting an explicit
scale format even when the source was moved to the left; oscillator outputs retain their own pane.
The engine gives every newly created financial pane after the main pane a 0.15 stretch relative to
the main pane: financial oscillators, external studies, CVD, delta, a host series placed or moved
into a new pane, and an empty `add_pane`. A host gets another height only by passing an explicit
stretch (`pane_stretch`, `move_to_pane(index, stretch)`); general-domain panes keep the full
stretch because they are chart panels rather than indicator panes. Because a separator drag
stores pane heights as pixel-sized stretch factors, the new pane's stretch scales with the main
pane's current factor so a recreated pane keeps its share instead of collapsing. A study placed
into an explicitly selected existing pane keeps that pane's user-selected height; every backend
renders the shared layout. `pane_height_share` reads a pane's height as a multiple of the main
pane's, independent of pixel size, and `set_pane_height_share` applies one (clamped to
`MIN_PANE_HEIGHT_SHARE`..=`MAX_PANE_HEIGHT_SHARE`), so a host that rebuilds a chart can restore
the heights the user chose. The input controller reports one coalesced `PanesResized` event per
pending queue when a separator drag or focused separator key changes pane heights, so hosts
persist them without polling. The volume average draws as a 1px guide line over the columns.
Host-computed scalar studies cross the same boundary through the external-study transaction. The
host supplies a stable study/output identity, generation, semantic presentation, stream requirement
metadata, timestamps, and nullable values. The engine validates the complete publication before
mutation and owns its bounded output registry, generation fence, series and dedicated-pane lifecycle,
price-format inheritance, retained chrome, group visibility, and group removal. Each output also
owns a typed `IndicatorOutputStyle` (color, width, line style, and its own visibility) that is
seeded once at creation from the chart palette and 2px, survives later pushes, and is reset with
the rest of chart styling. An output's own visibility is kept separate from the whole-study toggle,
so showing a study never restores a line the host hid. Removing one output series directly releases
its registry slot; a later push for that output installs it again. Provider sessions and the
computation of those values remain host-runtime responsibilities.
Options volume is an engine-owned study on that transaction (`set_options_volume`,
`update_options_volume`; browser `add_options_volume`). The host supplies only per-bar
non-negative call and put volume; the engine installs both outputs as one study in one compact
separate pane, stores puts below zero, formats the axis as volume, and paints calls and puts in the
painted bullish and bearish colors at frame time until a host style pins a color. The legend row,
group selection, visibility, and removal are the external-study paths. Generic output pushes cannot
take over an options-volume study id, and options volume cannot take over a generic study's id.
Open interest is likewise an engine-owned study on the same transaction (`set_open_interest`,
`set_open_interest_with_options`, `set_open_interest_options`, `update_open_interest`,
`open_interest_series`). The host supplies bar-aligned `OpenInterestBar` samples and
`OpenInterestOptions` (`OpenInterestStyle`: `Line` by default, or `Candles`, `Bars`, `Area`, plus
optional line/up/down colors); the engine derives continuous OHLC candles (inheriting each bar's
the prior close when omitted and retaining live intra-bar high/low wicks on the forming bar),
switches series kinds and colors in place without losing history or pane layout, formats the right
scale as volume, exposes localized OHLC (candles/bars) or close (line/area) legend values with
settings enabled, and owns visibility, chrome, language re-titling, and pane cleanup through the
external-study paths. Generic output pushes cannot take over an open-interest study id, and open
interest cannot take over a generic or options-volume study's id.
Liquidations is likewise an engine-owned study on the same transaction (`set_liquidations`,
`set_liquidations_with_options`, `set_liquidation_options`, `update_liquidations`,
`liquidation_series`, `liquidation_options`). The host supplies bar-aligned `LiquidationBar`
samples (`long_volume`, `short_volume`) and `LiquidationOptions` (`LiquidationStyle`: `Split` by
default with short liquidations rising above zero and long liquidations falling below zero,
`Stacked` rising upward from zero, or `Net` delta around zero, plus optional long/short colors);
the engine sums samples into their primary bars (see below), re-encodes and restyles series
in place without losing bar history or pane layout, formats the right scale as volume, exposes
localized positive Short/Long (or signed Net) legend values with settings enabled, and owns
visibility, chrome, language re-titling, and pane cleanup through the external-study paths.
Generic output pushes cannot take over a liquidations study id, and liquidations cannot take over
another specialized or generic study's id.
Options volume, open interest, and liquidations never change the primary series' time slots.
Each sample, bulk or streamed, maps to the primary bar that contains it (`bar_open <= t <
next_bar_open`; the newest bar ends one median bar interval after its open), and samples outside
the primary range are dropped. Several samples in one bar fold by kind: OHLC for open interest
(first open or the previous sample's close, max high, min low, last close) and sums for options
volume and liquidations, where a streamed sample at the newest sample's timestamp replaces it
and a later one in the same bar adds to the bar. Before the primary series has data, samples keep
their own timestamps.
Order-flow presentation is likewise installed and removed as one engine transaction. The engine
owns the shared trade-stream graph, footprint/CVD/delta series and panes, candle-to-footprint
cutover, retained indicator chrome, an optional big-trades indicator on the primary series, and
automatic 1-2-5 row-size policy. A product host supplies instrument/provider generation fencing, canonical bounded trades,
bar aggregation intent, current price metadata, and presentation preferences; it does not assemble
or tear down the dependent chart graph itself. Preference changes reconfigure the installed graph
in place, and older backfill pages join through the same presentation.
Financial
study persistence V3 stores binding definitions, dependency references, scalar inputs, volume inputs,
output styles, and optional customizable session / killzone definitions (`session_zones`, supporting up
to 16 editable time windows with overnight wrap, High/Low range boxes, labels, and any valid IANA
timezone via `IanaTimeZone` in `aeris_charts_core`) while leaving market history and ordinary series
data host-owned. Customizable session zones render in the shared primary-pane underlay pass across all
backends. Import drops saved bindings of retired study kinds (`ema_ribbon`, `market_structure`,
`fair_value_gaps`, `order_blocks`, and the legacy studies pruned in the indicator overhaul) together
with every binding computed from their outputs, renumbering the remaining dependency references, so an
older layout restores its other studies. Trade, quote, and
depth study inputs remain owned by the host market runtime: it supplies typed stream requirements and
generation-fenced borrowed views, while Charts receives only bounded scalar study output publications.
Charts must not retain a second tape/book or infer provider stream state from a rendered series. The
Terminal bridge now carries the transitive stream requirements as bounded output metadata and persists
only the validated host binding; this keeps the runtime-to-chart boundary explicit while allowing
downstream output presentation to retain its typed input contract.
