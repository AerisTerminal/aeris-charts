//! GPUI owns the cached paint ranges. Keep exact geometry keys for one frame,
//! never a fingerprint that could replay the wrong market data.
use super::*;
use gpui::{
    AnyElement, AppContext, Context, Entity, IntoElement, Render, StyleRefinement, Styled, canvas,
};

// Keep short runs on the direct path. Cap both GPUI view count and total
// copied operations plus commands. Dashed paths own variable-size arrays.
const MIN_ITEMS: usize = 128;
const MAX_VIEWS: usize = 32;
const MAX_ITEMS: usize = 65_536;

pub(crate) type GeometryCache = Vec<Entity<Geometry>>;

pub(crate) struct Geometry {
    revision: u64,
    transform: Transform,
    ops: Vec<SceneOp>,
    commands: Vec<PathCommand>,
    batcher: QuadBatcher,
    painted: bool,
    metrics: GpuiFrameMetrics,
}

impl Render for Geometry {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        canvas(
            |_, _, _| (),
            move |_, _, window, cx| {
                entity.update(cx, |geometry, _| {
                    geometry.painted = true;
                    geometry.metrics.reset_submission();
                    if let [SceneOp::Path { style, fill, .. }] = geometry.ops.as_slice() {
                        if let Some(path) =
                            build_commands(&geometry.commands, style, geometry.transform)
                        {
                            window.paint_path(path, to_background(*fill));
                        }
                    } else {
                        paint_quad_run(
                            &geometry.ops,
                            geometry.transform,
                            &mut geometry.batcher,
                            window,
                            &mut geometry.metrics,
                        );
                    }
                });
            },
        )
        .size_full()
    }
}

pub(super) struct Layer {
    pub(super) start: usize,
    pub(super) end: usize,
    entity: Entity<Geometry>,
    revision: u64,
    element: AnyElement,
}

impl Layer {
    pub(super) fn paint(
        mut self,
        window: &mut Window,
        cx: &mut App,
        metrics: &mut GpuiFrameMetrics,
    ) {
        window.with_id(self.revision, |window| self.element.paint(window, cx));
        let geometry = self.entity.read(cx);
        if geometry.painted {
            metrics.geometry_paints += 1;
        } else {
            metrics.geometry_replays += 1;
        }
        metrics.batched_quads += geometry.metrics.batched_quads;
        metrics.quad_batches += geometry.metrics.quad_batches;
    }
}

impl GpuiChartRenderer {
    /// Lower the current engine frame and prepare GPUI views for dense runs.
    /// Call in the prepaint closure of a GPUI canvas, once per chart.
    pub fn prepaint_frame(
        &mut self,
        prepared: &PreparedAerisFrame<'_>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<PrepaintedChart, GpuiRenderError> {
        let metrics = self.plan_frame(prepared, window.scale_factor())?;
        self.prepaint_planned_frame(prepared, bounds, window, cx, metrics)
    }

    /// Use an existing plan when neither the engine frame nor the DPR changed.
    pub fn prepaint_planned_frame(
        &mut self,
        prepared: &PreparedAerisFrame<'_>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
        metrics: GpuiFrameMetrics,
    ) -> Result<PrepaintedChart, GpuiRenderError> {
        prepared.validate_scale(window.scale_factor())?;
        let started = std::time::Instant::now();
        let scale = window.scale_factor();
        let viewport = AerisViewport::from_bounds(
            bounds.origin.x.into(),
            bounds.origin.y.into(),
            bounds.size.width.into(),
            bounds.size.height.into(),
        );
        let transform = Transform::new(viewport, scale);
        let plan = std::mem::take(&mut self.plan);
        let mut layers = VecDeque::new();
        let mut masks = SmallVec::<[ContentMask<Pixels>; 4]>::new();
        let mut remaining = MAX_ITEMS;
        let mut i = 0;
        while i < plan.ops.len() && layers.len() < MAX_VIEWS && remaining >= MIN_ITEMS {
            let start = i;
            let mask = masks
                .last()
                .copied()
                .unwrap_or_else(|| window.content_mask());
            i += 1;
            let commands = match &plan.ops[start] {
                SceneOp::PushClip(rect) => {
                    masks.push(mask.intersect(&ContentMask {
                        bounds: transform.bounds(*rect),
                    }));
                    continue;
                }
                SceneOp::PopClip => {
                    masks.pop();
                    continue;
                }
                SceneOp::Quad { .. } => {
                    let count = plain_quad_run(&plan.ops, start, plan.ops.len());
                    i = start + count.max(1);
                    &[][..]
                }
                SceneOp::Path {
                    first_command,
                    command_count,
                    style,
                    ..
                } => {
                    if matches!(style, PathStyleSpec::Stroke {dash_array,..} if !dash_array.is_empty())
                    {
                        continue;
                    }
                    plan.path_command_range(*first_command, *command_count)
                }
                _ => continue,
            };
            let ops = &plan.ops[start..i];
            let cost = ops.len() + commands.len();
            if !(MIN_ITEMS..=remaining).contains(&cost) {
                continue;
            }
            remaining -= cost;
            let slot = layers.len();
            if slot == self.geometry.len() {
                self.geometry.push(cx.new(|_| Geometry {
                    revision: 0,
                    transform,
                    ops: Vec::new(),
                    commands: Vec::new(),
                    batcher: QuadBatcher::default(),
                    painted: false,
                    metrics: GpuiFrameMetrics::default(),
                }));
            }
            let entity = self.geometry[slot].clone();
            // Changing the element ID invalidates the cached view in this same
            // prepaint. The entity and its allocation buffers survive a pan.
            let revision = entity.update(cx, |old, _| {
                old.painted = false;
                if old.transform != transform || old.ops != ops || old.commands != commands {
                    old.revision = old.revision.wrapping_add(1);
                    old.transform = transform;
                    if old.ops.capacity() > ops.len() * 2 {
                        old.ops = Vec::new();
                        old.batcher = QuadBatcher::default();
                    }
                    if old.commands.capacity() > commands.len() * 2 {
                        old.commands = Vec::new();
                    }
                    ops.clone_into(&mut old.ops);
                    commands.clone_into(&mut old.commands);
                }
                old.revision
            });
            let mut element = entity
                .clone()
                .cached(StyleRefinement::default().size_full())
                .into_any_element();
            window.with_content_mask(Some(mask), |window| {
                window.with_id(revision, |window| {
                    element.prepaint_as_root(
                        point(bounds.origin.x, bounds.origin.y),
                        bounds.size.into(),
                        window,
                        cx,
                    )
                });
            });
            layers.push_back(Layer {
                start,
                end: i,
                revision,
                entity,
                element,
            });
        }
        self.geometry.truncate(layers.len());
        Ok(PrepaintedChart {
            plan,
            background: Some(prepared.background),
            viewport,
            transform,
            metrics,
            layers,
            elapsed: started.elapsed().as_nanos() as u64,
        })
    }
}
