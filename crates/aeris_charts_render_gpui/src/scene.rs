//! The backend-neutral GPUI *scene plan*: an ordered list of exactly the draw calls GPUI can
//! make, carrying no GPUI types.
//!
//! Why an intermediate representation instead of calling `gpui::Window` straight from the `Prim`
//! match arm: GPUI painting needs a live window, a platform renderer, and a GPU. Lowering into
//! this plan first means the whole interesting half of the adapter — paint order, clipping,
//! snapping, gradient extents, dash expansion, tessellation, text placement — is ordinary
//! deterministic data that unit tests can assert on, on any machine, with GPUI not even compiled.
//! [`crate::backend`] is then a thin, near-branchless walk of this plan.
//!
//! Coordinates are **device (bitmap) px**, matching the `Prim` IR (`aeris_charts_render::draw_list`),
//! which already has the DPR baked in by the engine. GPUI's `paint_*` entry points take *logical*
//! px and scale by the window's scale factor themselves, so [`crate::backend`] divides by the
//! scale factor at the boundary — see [`crate::AerisViewport`].

use aeris_charts_render::color::Color;
use aeris_charts_render::draw_list::{ImageSampling, RasterImage};

/// An axis-aligned rectangle in device px.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DeviceRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl DeviceRect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Whether the rect covers no pixels. GPUI drops empty-bounds primitives itself
    /// (`Scene::insert_primitive`); dropping them here too keeps the metrics honest.
    ///
    /// A NaN extent counts as empty: it cannot be painted, and letting it through would put a NaN
    /// into GPUI's bounds tree, where it would corrupt the draw-order comparisons for the whole
    /// frame. `matches!(.., Some(Greater))` says that explicitly rather than relying on negated
    /// float comparisons.
    pub fn is_empty(&self) -> bool {
        use std::cmp::Ordering::Greater;
        !(matches!(self.w.partial_cmp(&0.0), Some(Greater))
            && matches!(self.h.partial_cmp(&0.0), Some(Greater)))
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// Intersection, or `None` when the two rects do not overlap.
    pub fn intersect(&self, other: &DeviceRect) -> Option<DeviceRect> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let r = self.right().min(other.right());
        let b = self.bottom().min(other.bottom());
        let out = DeviceRect::new(x, y, r - x, b - y);
        (!out.is_empty()).then_some(out)
    }
}

/// How a quad or mesh is filled.
///
/// `VGradient` is a two-stop top-to-bottom ramp over the primitive's **own bounds**. That is not a
/// simplification: GPUI gradients are bounds-relative, and every vertical gradient in the `Prim`
/// IR already spans exactly its primitive's extent — `Background`'s ramp spans its rect
/// (`canvas2d.rs`: `set_fill_vgradient(y, y + h, ..)`), and an `AreaFill`'s spans
/// `[y_top, y_bottom]`, which is precisely the bounding box of the traced path because the path
/// includes both the polyline and the `base_y` edge. [`crate::geometry`] rescales the stops for
/// the one case where Aeris's ramp is *wider* than the geometry (`build_area_fill` floors its
/// span at 1 px), so the mapping stays exact rather than approximate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    Solid(Color),
    VGradient { top: Color, bottom: Color },
}

impl Paint {
    /// Whether the paint contributes nothing (fully transparent).
    pub fn is_invisible(&self) -> bool {
        match self {
            Paint::Solid(c) => c.a() == 0,
            Paint::VGradient { top, bottom } => top.a() == 0 && bottom.a() == 0,
        }
    }
}

/// A text run to be shaped and painted.
///
/// Mirrors `Prim::Text` but resolves the anchor into a concrete left edge and baseline during
/// painting (see [`crate::text`]) — the plan keeps the semantic anchor so the shaping backend can
/// apply its own metrics.
#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    /// Aligned edge x in device px (meaning set by `align`).
    pub x: f32,
    /// Vertical **center** of the run in device px (Canvas `textBaseline: "middle"`).
    pub y: f32,
    pub text: String,
    pub color: Color,
    /// Font size in device px.
    pub size: f32,
    /// Fully-resolved family list (layout defaults already folded in by the engine).
    pub family: String,
    pub align: aeris_charts_render::draw_list::TextAlign,
    /// Numeric CSS font weight (100–900).
    pub weight: u16,
    pub italic: bool,
    /// Clockwise radians around the aligned `(x, y)` anchor.
    pub angle: f32,
}

/// One GPUI-bound draw command. The plan's `Vec<SceneOp>` order **is** the paint order.
#[derive(Clone, Debug, PartialEq)]
pub enum SceneOp {
    /// Restrict subsequent ops to `rect` → `gpui::Window::with_content_mask`.
    PushClip(DeviceRect),
    /// Undo the innermost [`SceneOp::PushClip`].
    PopClip,
    /// Axis-aligned quad → `gpui::Window::paint_quad`.
    ///
    /// `corner_radii` is left-top, right-top, right-bottom, left-bottom (the `Prim::RoundRect`
    /// order). A non-zero `border_width` paints an inner border in `border_color`, matching
    /// `PaintQuad`'s border semantics.
    Quad {
        rect: DeviceRect,
        fill: Paint,
        corner_radii: [f32; 4],
        border_width: f32,
        border_color: Color,
    },
    /// A run of [`PathCommand`]s over [`ScenePlan::path_commands`] → one `gpui::Path` built
    /// through `gpui::PathBuilder`, painted via `gpui::Window::paint_path`.
    ///
    /// May hold several closed subpaths (each its own `MoveTo`..`Close` run): [`PathStyleSpec`]
    /// always uses `FillRule::EvenOdd` for a fill, so a hole (an annulus, a lobe-split area/band
    /// fill) is just its outer and inner subpaths in one run, independent of winding direction.
    Path {
        first_command: u32,
        command_count: u32,
        style: PathStyleSpec,
        fill: Paint,
    },
    /// A shaped-and-painted text run → see [`crate::text`].
    Text(TextRun),
    /// Shared-frame raster image → `gpui::Window::paint_image`. `source` is the texel
    /// rectangle drawn into `rect`.
    Image {
        image: RasterImage,
        source: [f32; 4],
        rect: DeviceRect,
        opacity: f32,
        sampling: ImageSampling,
    },
}

/// Shape of the ends of an open subpath or a dash. Mirrors `gpui::LineCap`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineCap {
    #[default]
    Butt,
    Square,
    Round,
}

/// Shape of a stroke's corners. Mirrors `gpui::LineJoin`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineJoin {
    #[default]
    Miter,
    MiterClip,
    Round,
    Bevel,
}

/// How a [`SceneOp::Path`]'s contours become pixels. Mirrors `gpui::PathStyle`: a fill always
/// uses `FillRule::EvenOdd` (see [`SceneOp::Path`]'s doc comment on holes), so `Fill` carries no
/// fields; a stroke mirrors `gpui::StrokeOptions` plus the dash array.
#[derive(Clone, Debug, PartialEq)]
pub enum PathStyleSpec {
    Fill,
    Stroke {
        line_width: f32,
        line_cap: LineCap,
        line_join: LineJoin,
        miter_limit: f32,
        /// Device-px dash/gap run lengths (`gpui::PathBuilder::dash_array`). Empty paints a
        /// solid stroke.
        dash_array: Vec<f32>,
    },
}

impl PathStyleSpec {
    /// A solid (undashed), round-joined, butt-capped stroke of the given device-px width —
    /// the brush shape `geometry`'s stroke contours are traced for.
    pub fn stroke(line_width: f32) -> Self {
        Self::Stroke {
            line_width,
            line_cap: LineCap::Butt,
            line_join: LineJoin::Round,
            miter_limit: 4.0,
            dash_array: Vec::new(),
        }
    }
}

/// One step of a [`SceneOp::Path`] contour, in device px — this crate's own GPUI-free mirror of
/// `gpui::PathBuilder`'s op set. [`crate::backend::build_path`] replays a run of these through a
/// real `PathBuilder`; `add_polygon` and the builder's own transforms have no command here because
/// callers already emit the transformed `line_to` points directly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathCommand {
    MoveTo {
        x: f32,
        y: f32,
    },
    LineTo {
        x: f32,
        y: f32,
    },
    /// Quadratic bezier (`PathBuilder::curve_to`).
    QuadTo {
        ctrl_x: f32,
        ctrl_y: f32,
        x: f32,
        y: f32,
    },
    /// Cubic bezier (`PathBuilder::cubic_bezier_to`).
    CubicTo {
        ctrl_a_x: f32,
        ctrl_a_y: f32,
        ctrl_b_x: f32,
        ctrl_b_y: f32,
        x: f32,
        y: f32,
    },
    /// Elliptical arc (`PathBuilder::arc_to`); `x_rotation` is in degrees.
    ArcTo {
        radius_x: f32,
        radius_y: f32,
        x_rotation: f32,
        large_arc: bool,
        sweep: bool,
        x: f32,
        y: f32,
    },
    /// Close the current subpath with a straight line back to its last `MoveTo`.
    Close,
}

/// One lowered frame: the ordered ops plus the shared path-command pool their paths index.
///
/// Reused across frames via [`ScenePlan::clear`] so steady-state painting does not reallocate
/// for stable steady-state memory.
#[derive(Clone, Debug, Default)]
pub struct ScenePlan {
    pub ops: Vec<SceneOp>,
    pub path_commands: Vec<PathCommand>,
}

impl ScenePlan {
    /// Drop the contents but keep the allocations.
    pub fn clear(&mut self) {
        self.ops.clear();
        self.path_commands.clear();
    }

    /// The commands of one path op.
    pub fn path_command_range(&self, first_command: u32, command_count: u32) -> &[PathCommand] {
        let a = first_command as usize;
        let b = a.saturating_add(command_count as usize);
        self.path_commands.get(a..b).unwrap_or(&[])
    }

    /// Axis-aligned bounds of one path's on-curve and control points, or `None` when it has no
    /// commands. Used to derive bounds-relative gradient stops and to assert clipping in tests.
    /// Including control/arc-endpoint points makes this a conservative (never too small) bound,
    /// which is all the gradient-stop and clip-assertion callers need.
    pub fn path_bounds(&self, first_command: u32, command_count: u32) -> Option<DeviceRect> {
        let cmds = self.path_command_range(first_command, command_count);
        let mut bounds: Option<(f32, f32, f32, f32)> = None;
        let mut extend = |x: f32, y: f32| match &mut bounds {
            None => bounds = Some((x, y, x, y)),
            Some((x0, y0, x1, y1)) => {
                *x0 = x0.min(x);
                *y0 = y0.min(y);
                *x1 = x1.max(x);
                *y1 = y1.max(y);
            }
        };
        for cmd in cmds {
            match *cmd {
                PathCommand::MoveTo { x, y } | PathCommand::LineTo { x, y } => extend(x, y),
                PathCommand::QuadTo {
                    ctrl_x,
                    ctrl_y,
                    x,
                    y,
                } => {
                    extend(ctrl_x, ctrl_y);
                    extend(x, y);
                }
                PathCommand::CubicTo {
                    ctrl_a_x,
                    ctrl_a_y,
                    ctrl_b_x,
                    ctrl_b_y,
                    x,
                    y,
                } => {
                    extend(ctrl_a_x, ctrl_a_y);
                    extend(ctrl_b_x, ctrl_b_y);
                    extend(x, y);
                }
                PathCommand::ArcTo { x, y, .. } => extend(x, y),
                PathCommand::Close => {}
            }
        }
        bounds.map(|(x0, y0, x1, y1)| DeviceRect::new(x0, y0, x1 - x0, y1 - y0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_rects_are_detected_including_nan() {
        assert!(DeviceRect::new(0.0, 0.0, 0.0, 5.0).is_empty());
        assert!(DeviceRect::new(0.0, 0.0, 5.0, -1.0).is_empty());
        assert!(DeviceRect::new(0.0, 0.0, f32::NAN, 5.0).is_empty());
        assert!(!DeviceRect::new(0.0, 0.0, 1.0, 1.0).is_empty());
    }

    #[test]
    fn intersect_returns_none_when_disjoint() {
        let a = DeviceRect::new(0.0, 0.0, 10.0, 10.0);
        let b = DeviceRect::new(20.0, 0.0, 10.0, 10.0);
        assert_eq!(a.intersect(&b), None);
        let c = DeviceRect::new(5.0, 5.0, 10.0, 10.0);
        assert_eq!(a.intersect(&c), Some(DeviceRect::new(5.0, 5.0, 5.0, 5.0)));
    }

    #[test]
    fn path_bounds_covers_every_point_including_controls() {
        let mut plan = ScenePlan::default();
        plan.path_commands.extend([
            PathCommand::MoveTo { x: 3.0, y: 4.0 },
            PathCommand::LineTo { x: -1.0, y: 9.0 },
            PathCommand::QuadTo {
                ctrl_x: 20.0,
                ctrl_y: 0.0,
                x: 5.0,
                y: 2.0,
            },
        ]);
        assert_eq!(
            plan.path_bounds(0, 3),
            Some(DeviceRect::new(-1.0, 0.0, 21.0, 9.0))
        );
        assert_eq!(plan.path_bounds(0, 0), None);
    }

    #[test]
    fn out_of_range_path_slices_are_empty_not_panics() {
        let plan = ScenePlan::default();
        assert!(plan.path_command_range(10, 3).is_empty());
        assert_eq!(plan.path_bounds(u32::MAX, u32::MAX), None);
    }

    #[test]
    fn clear_keeps_capacity() {
        let mut plan = ScenePlan::default();
        plan.path_commands
            .extend([PathCommand::MoveTo { x: 1.0, y: 2.0 }; 8]);
        plan.ops.push(SceneOp::PopClip);
        let cap = plan.path_commands.capacity();
        plan.clear();
        assert!(plan.ops.is_empty() && plan.path_commands.is_empty());
        assert_eq!(plan.path_commands.capacity(), cap);
    }

    #[test]
    fn fully_transparent_paints_are_invisible() {
        assert!(Paint::Solid(Color::rgba(1, 2, 3, 0)).is_invisible());
        assert!(!Paint::Solid(Color::rgba(1, 2, 3, 1)).is_invisible());
        assert!(
            Paint::VGradient {
                top: Color::rgba(0, 0, 0, 0),
                bottom: Color::rgba(9, 9, 9, 0),
            }
            .is_invisible()
        );
        assert!(
            !Paint::VGradient {
                top: Color::rgba(0, 0, 0, 0),
                bottom: Color::rgba(9, 9, 9, 5),
            }
            .is_invisible()
        );
    }
}
