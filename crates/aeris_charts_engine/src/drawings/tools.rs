//! Compile-time drawing-tool catalog.
//!
//! Tool semantics belong here rather than in browser/native hosts.  The catalog is deliberately
//! static: Aeris needs one deterministic implementation shared by every backend, not a runtime
//! plugin registry.  New built-in tools should describe their placement/editing invariants here
//! and keep only genuinely tool-specific geometry/math in the drawing engine.

use super::DrawingKind;
use aeris_charts_render::draw_list::LineStyle;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrawingPlacement {
    /// Place a fixed number of anchors from ordinary click/tap activations.
    ClickAnchors { count: u8 },
    /// One click commits a tool-specific preset geometry around that semantic origin. The preset
    /// owns its generated defining points; the host still forwards an ordinary activation.
    SingleClickPreset { points: u8 },
    /// Place a fixed number of anchors immediately from pointer press.  This is currently the text
    /// tool so the platform editor can open without a trailing compatibility click.
    PressAnchors { count: u8 },
    /// Repeated clicks/taps append anchors until an explicit finish action.
    MultiClick { minimum: u8 },
    /// Pointer-down / move / pointer-up capture with engine-owned sample decimation.
    Freehand { minimum: u8 },
}

impl DrawingPlacement {
    pub(crate) const fn minimum_points(self) -> usize {
        match self {
            Self::ClickAnchors { count }
            | Self::PressAnchors { count }
            | Self::SingleClickPreset { points: count } => count as usize,
            Self::MultiClick { minimum } | Self::Freehand { minimum } => minimum as usize,
        }
    }

    pub(crate) const fn valid_point_count(self, count: usize) -> bool {
        match self {
            Self::ClickAnchors { count: exact }
            | Self::PressAnchors { count: exact }
            | Self::SingleClickPreset { points: exact } => count == exact as usize,
            Self::MultiClick { minimum } | Self::Freehand { minimum } => count >= minimum as usize,
        }
    }

    pub(crate) const fn is_sequence(self) -> bool {
        matches!(self, Self::MultiClick { .. })
    }

    pub(crate) const fn is_freehand(self) -> bool {
        matches!(self, Self::Freehand { .. })
    }

    pub(crate) const fn places_on_press(self) -> bool {
        matches!(self, Self::PressAnchors { .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrawingHandleMode {
    None,
    Anchors,
    Endpoints,
    RectangleBounds,
    /// A shape inscribed in its two-corner bounds (the ellipse): only the four edge midpoints,
    /// which lie on the shape, are handles; each resizes one edge like the rectangle's.
    BoundsEdges,
    /// One handle on anchor `index`, square or round: the callout's pointer tip, the signpost's
    /// post top. The other anchors move with the body.
    OneAnchor {
        index: u8,
        square: bool,
    },
    /// An icon's square box with four round corner handles (`Anchor(0..4)`, clockwise from top
    /// left) that resize it about its anchor.
    IconBox,
    Position,
}

impl DrawingHandleMode {
    /// The `rectangle_anchors` slots a bounds-driven mode exposes as handles.
    pub(crate) const fn bounds_slots(self) -> Option<&'static [usize]> {
        match self {
            Self::RectangleBounds => Some(&[0, 1, 2, 3, 4, 5, 6, 7]),
            Self::BoundsEdges => Some(&[1, 3, 5, 7]),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrawingMovementAxis {
    Both,
    HorizontalOnly,
    VerticalOnly,
}

impl DrawingMovementAxis {
    pub(crate) const fn constrain(self, dx: f64, dy: f64) -> (f64, f64) {
        match self {
            Self::Both => (dx, dy),
            Self::HorizontalOnly => (dx, 0.0),
            Self::VerticalOnly => (0.0, dy),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrawingStraightenMode {
    None,
    Segment45,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrawingLogicalExtent {
    Finite,
    Full,
    FromFirst,
    Ray,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrawingPriceExtent {
    Finite,
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DrawingToolSpec {
    pub(crate) kind: DrawingKind,
    pub(crate) wire_id: u8,
    pub(crate) name: &'static str,
    pub(crate) placement: DrawingPlacement,
    pub(crate) handles: DrawingHandleMode,
    pub(crate) movement_axis: DrawingMovementAxis,
    pub(crate) straighten: DrawingStraightenMode,
    pub(crate) logical_extent: DrawingLogicalExtent,
    pub(crate) price_extent: DrawingPriceExtent,
    /// Conservative semantic-bounds expansion for curved/freehand interpolation.
    pub(crate) bounds_padding_ratio: f64,
    pub(crate) default_width: f64,
    /// Stroke style, and for level tools every level's style, of a newly created drawing. Host
    /// options and later edits override it per drawing.
    pub(crate) default_style: LineStyle,
    /// Placement commits directly into a platform text-edit session.  The editor itself remains a
    /// host concern, but the decision that this tool requests one is canonical engine metadata.
    pub(crate) requests_text_editor: bool,
}

/// Stroke width of the straight-line tools (trend, horizontal, vertical, ray, extended, info,
/// angle, cross, and arrow lines). Shapes, channels, and multi-level tools keep a 1 px stroke.
const LINE_TOOL_WIDTH: f64 = 2.0;

const TREND_LINE: DrawingToolSpec = DrawingToolSpec {
    kind: DrawingKind::TrendLine,
    wire_id: 0,
    name: "trend_line",
    placement: DrawingPlacement::ClickAnchors { count: 2 },
    handles: DrawingHandleMode::Anchors,
    movement_axis: DrawingMovementAxis::Both,
    straighten: DrawingStraightenMode::Segment45,
    logical_extent: DrawingLogicalExtent::Finite,
    price_extent: DrawingPriceExtent::Finite,
    bounds_padding_ratio: 0.0,
    default_width: LINE_TOOL_WIDTH,
    default_style: LineStyle::Solid,
    requests_text_editor: false,
};

const HORIZONTAL_LINE: DrawingToolSpec = DrawingToolSpec {
    kind: DrawingKind::HorizontalLine,
    wire_id: 1,
    name: "horizontal_line",
    placement: DrawingPlacement::ClickAnchors { count: 1 },
    handles: DrawingHandleMode::Anchors,
    movement_axis: DrawingMovementAxis::VerticalOnly,
    straighten: DrawingStraightenMode::None,
    logical_extent: DrawingLogicalExtent::Full,
    price_extent: DrawingPriceExtent::Finite,
    bounds_padding_ratio: 0.0,
    default_width: LINE_TOOL_WIDTH,
    default_style: LineStyle::Solid,
    requests_text_editor: false,
};

const HORIZONTAL_RAY: DrawingToolSpec = DrawingToolSpec {
    kind: DrawingKind::HorizontalRay,
    wire_id: 2,
    name: "horizontal_ray",
    placement: DrawingPlacement::ClickAnchors { count: 1 },
    handles: DrawingHandleMode::Anchors,
    movement_axis: DrawingMovementAxis::Both,
    straighten: DrawingStraightenMode::None,
    logical_extent: DrawingLogicalExtent::FromFirst,
    price_extent: DrawingPriceExtent::Finite,
    bounds_padding_ratio: 0.0,
    default_width: LINE_TOOL_WIDTH,
    default_style: LineStyle::Solid,
    requests_text_editor: false,
};

const VERTICAL_LINE: DrawingToolSpec = DrawingToolSpec {
    kind: DrawingKind::VerticalLine,
    wire_id: 3,
    name: "vertical_line",
    placement: DrawingPlacement::ClickAnchors { count: 1 },
    handles: DrawingHandleMode::Anchors,
    movement_axis: DrawingMovementAxis::HorizontalOnly,
    straighten: DrawingStraightenMode::None,
    logical_extent: DrawingLogicalExtent::Finite,
    price_extent: DrawingPriceExtent::Full,
    bounds_padding_ratio: 0.0,
    default_width: LINE_TOOL_WIDTH,
    default_style: LineStyle::Solid,
    requests_text_editor: false,
};

const RECTANGLE: DrawingToolSpec = DrawingToolSpec {
    kind: DrawingKind::Rectangle,
    wire_id: 4,
    name: "rectangle",
    placement: DrawingPlacement::ClickAnchors { count: 2 },
    handles: DrawingHandleMode::RectangleBounds,
    movement_axis: DrawingMovementAxis::Both,
    straighten: DrawingStraightenMode::Square,
    logical_extent: DrawingLogicalExtent::Finite,
    price_extent: DrawingPriceExtent::Finite,
    bounds_padding_ratio: 0.0,
    default_width: 1.0,
    default_style: LineStyle::Solid,
    requests_text_editor: false,
};

const TEXT: DrawingToolSpec = DrawingToolSpec {
    kind: DrawingKind::Text,
    wire_id: 5,
    name: "text",
    placement: DrawingPlacement::PressAnchors { count: 1 },
    handles: DrawingHandleMode::None,
    movement_axis: DrawingMovementAxis::Both,
    straighten: DrawingStraightenMode::None,
    logical_extent: DrawingLogicalExtent::Finite,
    price_extent: DrawingPriceExtent::Finite,
    bounds_padding_ratio: 0.0,
    default_width: 1.0,
    default_style: LineStyle::Solid,
    requests_text_editor: true,
};

const BRUSH: DrawingToolSpec = DrawingToolSpec {
    kind: DrawingKind::Brush,
    wire_id: 6,
    name: "brush",
    placement: DrawingPlacement::Freehand { minimum: 2 },
    handles: DrawingHandleMode::Endpoints,
    movement_axis: DrawingMovementAxis::Both,
    straighten: DrawingStraightenMode::None,
    logical_extent: DrawingLogicalExtent::Finite,
    price_extent: DrawingPriceExtent::Finite,
    bounds_padding_ratio: 0.25,
    default_width: 4.0,
    default_style: LineStyle::Solid,
    requests_text_editor: false,
};

const PATH: DrawingToolSpec = DrawingToolSpec {
    kind: DrawingKind::Path,
    wire_id: 7,
    name: "path",
    placement: DrawingPlacement::MultiClick { minimum: 2 },
    handles: DrawingHandleMode::Anchors,
    movement_axis: DrawingMovementAxis::Both,
    straighten: DrawingStraightenMode::None,
    logical_extent: DrawingLogicalExtent::Finite,
    price_extent: DrawingPriceExtent::Finite,
    bounds_padding_ratio: 0.0,
    default_width: 1.0,
    default_style: LineStyle::Solid,
    requests_text_editor: false,
};

const LONG_POSITION: DrawingToolSpec = DrawingToolSpec {
    kind: DrawingKind::LongPosition,
    wire_id: 8,
    name: "long_position",
    placement: DrawingPlacement::SingleClickPreset { points: 3 },
    handles: DrawingHandleMode::Position,
    movement_axis: DrawingMovementAxis::Both,
    straighten: DrawingStraightenMode::None,
    logical_extent: DrawingLogicalExtent::Finite,
    price_extent: DrawingPriceExtent::Finite,
    bounds_padding_ratio: 0.0,
    default_width: 1.0,
    default_style: LineStyle::Solid,
    requests_text_editor: false,
};

const SHORT_POSITION: DrawingToolSpec = DrawingToolSpec {
    kind: DrawingKind::ShortPosition,
    wire_id: 9,
    name: "short_position",
    placement: DrawingPlacement::SingleClickPreset { points: 3 },
    handles: DrawingHandleMode::Position,
    movement_axis: DrawingMovementAxis::Both,
    straighten: DrawingStraightenMode::None,
    logical_extent: DrawingLogicalExtent::Finite,
    price_extent: DrawingPriceExtent::Finite,
    bounds_padding_ratio: 0.0,
    default_width: 1.0,
    default_style: LineStyle::Solid,
    requests_text_editor: false,
};

const FIXED_RANGE_VOLUME_PROFILE: DrawingToolSpec = DrawingToolSpec {
    kind: DrawingKind::FixedRangeVolumeProfile,
    wire_id: 10,
    name: "fixed_range_volume_profile",
    placement: DrawingPlacement::ClickAnchors { count: 2 },
    handles: DrawingHandleMode::RectangleBounds,
    movement_axis: DrawingMovementAxis::Both,
    straighten: DrawingStraightenMode::None,
    logical_extent: DrawingLogicalExtent::Finite,
    price_extent: DrawingPriceExtent::Finite,
    bounds_padding_ratio: 0.0,
    default_width: 1.0,
    default_style: LineStyle::Solid,
    requests_text_editor: false,
};

const ANCHORED_VOLUME_PROFILE: DrawingToolSpec = DrawingToolSpec {
    kind: DrawingKind::AnchoredVolumeProfile,
    wire_id: 11,
    name: "anchored_volume_profile",
    placement: DrawingPlacement::ClickAnchors { count: 1 },
    handles: DrawingHandleMode::Anchors,
    movement_axis: DrawingMovementAxis::HorizontalOnly,
    straighten: DrawingStraightenMode::None,
    logical_extent: DrawingLogicalExtent::FromFirst,
    price_extent: DrawingPriceExtent::Full,
    bounds_padding_ratio: 0.0,
    default_width: 1.0,
    default_style: LineStyle::Solid,
    requests_text_editor: false,
};

const ANCHORED_VWAP: DrawingToolSpec = DrawingToolSpec {
    kind: DrawingKind::AnchoredVwap,
    wire_id: 12,
    name: "anchored_vwap",
    placement: DrawingPlacement::ClickAnchors { count: 1 },
    handles: DrawingHandleMode::Anchors,
    movement_axis: DrawingMovementAxis::HorizontalOnly,
    straighten: DrawingStraightenMode::None,
    logical_extent: DrawingLogicalExtent::FromFirst,
    price_extent: DrawingPriceExtent::Full,
    bounds_padding_ratio: 0.0,
    default_width: 1.0,
    default_style: LineStyle::Solid,
    requests_text_editor: false,
};

/// Measuring tools share one placement contract: two clicks (or a Shift press-drag for the
/// transient measure), slot/tick-snapped anchors, and an editable start/end pair.
const fn measure_spec(kind: DrawingKind, wire_id: u8, name: &'static str) -> DrawingToolSpec {
    DrawingToolSpec {
        kind,
        wire_id,
        name,
        placement: DrawingPlacement::ClickAnchors { count: 2 },
        handles: DrawingHandleMode::Anchors,
        movement_axis: DrawingMovementAxis::Both,
        straighten: DrawingStraightenMode::None,
        logical_extent: DrawingLogicalExtent::Finite,
        price_extent: DrawingPriceExtent::Finite,
        bounds_padding_ratio: 0.0,
        default_width: 1.0,
        default_style: LineStyle::Solid,
        requests_text_editor: false,
    }
}

const PRICE_RANGE: DrawingToolSpec = measure_spec(DrawingKind::PriceRange, 13, "price_range");
const DATE_RANGE: DrawingToolSpec = measure_spec(DrawingKind::DateRange, 14, "date_range");
const DATE_PRICE_RANGE: DrawingToolSpec =
    measure_spec(DrawingKind::DatePriceRange, 15, "date_price_range");

const fn line_spec(kind: DrawingKind, wire_id: u8, name: &'static str) -> DrawingToolSpec {
    DrawingToolSpec {
        kind,
        wire_id,
        name,
        ..TREND_LINE
    }
}

const RAY: DrawingToolSpec = DrawingToolSpec {
    logical_extent: DrawingLogicalExtent::Ray,
    price_extent: DrawingPriceExtent::Full,
    ..line_spec(DrawingKind::Ray, 16, "ray")
};
const EXTENDED_LINE: DrawingToolSpec = DrawingToolSpec {
    logical_extent: DrawingLogicalExtent::Full,
    price_extent: DrawingPriceExtent::Full,
    ..line_spec(DrawingKind::ExtendedLine, 17, "extended_line")
};
const INFO_LINE: DrawingToolSpec = line_spec(DrawingKind::InfoLine, 18, "info_line");
const TREND_ANGLE: DrawingToolSpec = line_spec(DrawingKind::TrendAngle, 19, "trend_angle");
const CROSS_LINE: DrawingToolSpec = DrawingToolSpec {
    kind: DrawingKind::CrossLine,
    wire_id: 20,
    name: "cross_line",
    placement: DrawingPlacement::ClickAnchors { count: 1 },
    straighten: DrawingStraightenMode::None,
    logical_extent: DrawingLogicalExtent::Full,
    price_extent: DrawingPriceExtent::Full,
    ..TREND_LINE
};
const ARROW_LINE: DrawingToolSpec = line_spec(DrawingKind::ArrowLine, 21, "arrow_line");

const fn channel_spec(
    kind: DrawingKind,
    wire_id: u8,
    name: &'static str,
    anchors: u8,
) -> DrawingToolSpec {
    DrawingToolSpec {
        kind,
        wire_id,
        name,
        placement: DrawingPlacement::ClickAnchors { count: anchors },
        straighten: DrawingStraightenMode::None,
        price_extent: DrawingPriceExtent::Full,
        default_width: 1.0,
        ..TREND_LINE
    }
}

const PARALLEL_CHANNEL: DrawingToolSpec =
    channel_spec(DrawingKind::ParallelChannel, 22, "parallel_channel", 3);
const REGRESSION_TREND: DrawingToolSpec = DrawingToolSpec {
    price_extent: DrawingPriceExtent::Full,
    ..shape_spec(DrawingKind::RegressionTrend, 23, "regression_trend", 2)
};
const FLAT_TOP_CHANNEL: DrawingToolSpec =
    channel_spec(DrawingKind::FlatTopChannel, 24, "flat_top_channel", 3);
const FLAT_BOTTOM_CHANNEL: DrawingToolSpec =
    channel_spec(DrawingKind::FlatBottomChannel, 25, "flat_bottom_channel", 3);
const DISJOINT_CHANNEL: DrawingToolSpec =
    channel_spec(DrawingKind::DisjointChannel, 26, "disjoint_channel", 4);
const POLYLINE: DrawingToolSpec = DrawingToolSpec {
    kind: DrawingKind::Polyline,
    wire_id: 34,
    name: "polyline",
    ..PATH
};
const HIGHLIGHTER: DrawingToolSpec = DrawingToolSpec {
    kind: DrawingKind::Highlighter,
    wire_id: 35,
    name: "highlighter",
    default_width: 22.0,
    ..BRUSH
};

const fn shape_spec(
    kind: DrawingKind,
    wire_id: u8,
    name: &'static str,
    count: u8,
) -> DrawingToolSpec {
    DrawingToolSpec {
        kind,
        wire_id,
        name,
        placement: DrawingPlacement::ClickAnchors { count },
        straighten: DrawingStraightenMode::None,
        default_width: 1.0,
        ..TREND_LINE
    }
}

const ROTATED_RECTANGLE: DrawingToolSpec = DrawingToolSpec {
    logical_extent: DrawingLogicalExtent::Full,
    price_extent: DrawingPriceExtent::Full,
    ..shape_spec(DrawingKind::RotatedRectangle, 27, "rotated_rectangle", 3)
};
const ELLIPSE: DrawingToolSpec = DrawingToolSpec {
    handles: DrawingHandleMode::BoundsEdges,
    ..shape_spec(DrawingKind::Ellipse, 28, "ellipse", 2)
};
const CIRCLE: DrawingToolSpec = DrawingToolSpec {
    logical_extent: DrawingLogicalExtent::Full,
    price_extent: DrawingPriceExtent::Full,
    ..shape_spec(DrawingKind::Circle, 29, "circle", 2)
};
const TRIANGLE: DrawingToolSpec = shape_spec(DrawingKind::Triangle, 30, "triangle", 3);
const ARC: DrawingToolSpec = DrawingToolSpec {
    logical_extent: DrawingLogicalExtent::Full,
    price_extent: DrawingPriceExtent::Full,
    ..shape_spec(DrawingKind::Arc, 31, "arc", 3)
};
const CURVE: DrawingToolSpec = shape_spec(DrawingKind::Curve, 32, "curve", 3);
const DOUBLE_CURVE: DrawingToolSpec = shape_spec(DrawingKind::DoubleCurve, 33, "double_curve", 4);
/// Fibonacci tools span the full price range and draw dashed by default.
const fn fibonacci_spec(
    kind: DrawingKind,
    wire_id: u8,
    name: &'static str,
    count: u8,
) -> DrawingToolSpec {
    DrawingToolSpec {
        price_extent: DrawingPriceExtent::Full,
        default_style: LineStyle::Dashed,
        ..shape_spec(kind, wire_id, name, count)
    }
}

const FIBONACCI_RETRACEMENT: DrawingToolSpec = fibonacci_spec(
    DrawingKind::FibonacciRetracement,
    36,
    "fibonacci_retracement",
    2,
);
const FIBONACCI_EXTENSION: DrawingToolSpec = fibonacci_spec(
    DrawingKind::FibonacciExtension,
    37,
    "fibonacci_extension",
    3,
);
const FIBONACCI_CHANNEL: DrawingToolSpec =
    fibonacci_spec(DrawingKind::FibonacciChannel, 38, "fibonacci_channel", 3);
const FIBONACCI_TIME_ZONES: DrawingToolSpec = fibonacci_spec(
    DrawingKind::FibonacciTimeZones,
    39,
    "fibonacci_time_zones",
    2,
);
const FIBONACCI_TREND_TIME: DrawingToolSpec = fibonacci_spec(
    DrawingKind::FibonacciTrendTime,
    40,
    "fibonacci_trend_time",
    3,
);
const FIBONACCI_SPEED_FAN: DrawingToolSpec =
    fibonacci_spec(DrawingKind::FibonacciSpeedFan, 41, "fibonacci_speed_fan", 2);
const FIBONACCI_SPEED_ARCS: DrawingToolSpec = DrawingToolSpec {
    logical_extent: DrawingLogicalExtent::Full,
    ..fibonacci_spec(
        DrawingKind::FibonacciSpeedArcs,
        42,
        "fibonacci_speed_arcs",
        2,
    )
};
const FIBONACCI_CIRCLES: DrawingToolSpec = DrawingToolSpec {
    logical_extent: DrawingLogicalExtent::Full,
    ..fibonacci_spec(DrawingKind::FibonacciCircles, 43, "fibonacci_circles", 2)
};
const FIBONACCI_SPIRAL: DrawingToolSpec = DrawingToolSpec {
    logical_extent: DrawingLogicalExtent::Full,
    ..fibonacci_spec(DrawingKind::FibonacciSpiral, 44, "fibonacci_spiral", 2)
};
const FIBONACCI_WEDGE: DrawingToolSpec = DrawingToolSpec {
    logical_extent: DrawingLogicalExtent::Full,
    ..fibonacci_spec(DrawingKind::FibonacciWedge, 45, "fibonacci_wedge", 3)
};
const fn pitchfork_spec(kind: DrawingKind, wire_id: u8, name: &'static str) -> DrawingToolSpec {
    DrawingToolSpec {
        logical_extent: DrawingLogicalExtent::Full,
        price_extent: DrawingPriceExtent::Full,
        ..shape_spec(kind, wire_id, name, 3)
    }
}
const ANDREWS_PITCHFORK: DrawingToolSpec =
    pitchfork_spec(DrawingKind::AndrewsPitchfork, 46, "andrews_pitchfork");
const SCHIFF_PITCHFORK: DrawingToolSpec =
    pitchfork_spec(DrawingKind::SchiffPitchfork, 47, "schiff_pitchfork");
const MODIFIED_SCHIFF_PITCHFORK: DrawingToolSpec = pitchfork_spec(
    DrawingKind::ModifiedSchiffPitchfork,
    48,
    "modified_schiff_pitchfork",
);
const INSIDE_PITCHFORK: DrawingToolSpec =
    pitchfork_spec(DrawingKind::InsidePitchfork, 49, "inside_pitchfork");
const PITCHFAN: DrawingToolSpec = pitchfork_spec(DrawingKind::Pitchfan, 50, "pitchfan");
const PATTERN_XABCD: DrawingToolSpec =
    shape_spec(DrawingKind::PatternXabcd, 51, "pattern_xabcd", 5);
const PATTERN_CYPHER: DrawingToolSpec =
    shape_spec(DrawingKind::PatternCypher, 52, "pattern_cypher", 5);
const PATTERN_ABCD: DrawingToolSpec = shape_spec(DrawingKind::PatternAbcd, 53, "pattern_abcd", 4);
const PATTERN_HEAD_SHOULDERS: DrawingToolSpec = shape_spec(
    DrawingKind::PatternHeadShoulders,
    54,
    "pattern_head_shoulders",
    7,
);
const PATTERN_TRIANGLE: DrawingToolSpec =
    shape_spec(DrawingKind::PatternTriangle, 55, "pattern_triangle", 5);
const PATTERN_THREE_DRIVES: DrawingToolSpec = shape_spec(
    DrawingKind::PatternThreeDrives,
    56,
    "pattern_three_drives",
    6,
);
const ELLIOTT_IMPULSE: DrawingToolSpec =
    shape_spec(DrawingKind::ElliottImpulse, 57, "elliott_impulse", 6);
const ELLIOTT_CORRECTION: DrawingToolSpec =
    shape_spec(DrawingKind::ElliottCorrection, 58, "elliott_correction", 4);
const ELLIOTT_TRIANGLE: DrawingToolSpec =
    shape_spec(DrawingKind::ElliottTriangle, 59, "elliott_triangle", 6);
const ELLIOTT_DOUBLE_COMBINATION: DrawingToolSpec = shape_spec(
    DrawingKind::ElliottDoubleCombination,
    60,
    "elliott_double_combination",
    4,
);
const ELLIOTT_TRIPLE_COMBINATION: DrawingToolSpec = shape_spec(
    DrawingKind::ElliottTripleCombination,
    61,
    "elliott_triple_combination",
    6,
);
const CYCLIC_LINES: DrawingToolSpec = DrawingToolSpec {
    logical_extent: DrawingLogicalExtent::Full,
    price_extent: DrawingPriceExtent::Full,
    ..shape_spec(DrawingKind::CyclicLines, 62, "cyclic_lines", 2)
};
const TIME_CYCLES: DrawingToolSpec = DrawingToolSpec {
    logical_extent: DrawingLogicalExtent::Ray,
    price_extent: DrawingPriceExtent::Full,
    ..shape_spec(DrawingKind::TimeCycles, 63, "time_cycles", 2)
};
const SINE_LINE: DrawingToolSpec = DrawingToolSpec {
    logical_extent: DrawingLogicalExtent::Ray,
    ..shape_spec(DrawingKind::SineLine, 64, "sine_line", 2)
};
/// Icon-drawn tools select with a resizable box (`DrawingHandleMode::IconBox`).
const fn icon_spec(kind: DrawingKind, wire_id: u8, name: &'static str) -> DrawingToolSpec {
    DrawingToolSpec {
        handles: DrawingHandleMode::IconBox,
        ..shape_spec(kind, wire_id, name, 1)
    }
}
const ARROW_MARKER_UP: DrawingToolSpec =
    icon_spec(DrawingKind::ArrowMarkerUp, 65, "arrow_marker_up");
const ARROW_MARKER_DOWN: DrawingToolSpec =
    icon_spec(DrawingKind::ArrowMarkerDown, 66, "arrow_marker_down");
const ARROW_MARKER_LEFT: DrawingToolSpec =
    icon_spec(DrawingKind::ArrowMarkerLeft, 67, "arrow_marker_left");
const ARROW_MARKER_RIGHT: DrawingToolSpec =
    icon_spec(DrawingKind::ArrowMarkerRight, 68, "arrow_marker_right");
const FLAG_MARK: DrawingToolSpec = shape_spec(DrawingKind::FlagMark, 69, "flag_mark", 1);
/// A signpost drops from one click: the post's base on the clicked bar and its text box a fixed
/// height above (the preset owns the second point). Only the post top is a handle.
const SIGNPOST: DrawingToolSpec = DrawingToolSpec {
    placement: DrawingPlacement::SingleClickPreset { points: 2 },
    handles: DrawingHandleMode::OneAnchor {
        index: 1,
        square: true,
    },
    ..text_annotation_spec(DrawingKind::Signpost, 70, "signpost", 2)
};
/// Note, comment, callout, price note, and signpost paint a text box resolved by the shared
/// annotation layout (annotations.rs) and edit through the engine text editor.
const fn text_annotation_spec(
    kind: DrawingKind,
    wire_id: u8,
    name: &'static str,
    count: u8,
) -> DrawingToolSpec {
    DrawingToolSpec {
        kind,
        wire_id,
        name,
        placement: DrawingPlacement::ClickAnchors { count },
        handles: DrawingHandleMode::Anchors,
        default_style: LineStyle::Solid,
        requests_text_editor: true,
        ..TEXT
    }
}
/// A note pins a box (second anchor) to a point (first anchor) with a leader line.
const NOTE: DrawingToolSpec = text_annotation_spec(DrawingKind::Note, 71, "note", 2);
const COMMENT: DrawingToolSpec = text_annotation_spec(DrawingKind::Comment, 72, "comment", 1);
/// A callout points a wedge from its tip (first anchor, the only handle) to its box.
const CALLOUT: DrawingToolSpec = DrawingToolSpec {
    handles: DrawingHandleMode::OneAnchor {
        index: 0,
        square: false,
    },
    ..text_annotation_spec(DrawingKind::Callout, 73, "callout", 2)
};
/// A price note tags its first anchor's price above a line to its second anchor; the tag shows
/// the price, so it opens no text editor.
const PRICE_NOTE: DrawingToolSpec = DrawingToolSpec {
    default_style: LineStyle::Solid,
    requests_text_editor: false,
    ..text_annotation_spec(DrawingKind::PriceNote, 74, "price_note", 2)
};
const PRICE_LABEL: DrawingToolSpec = DrawingToolSpec {
    logical_extent: DrawingLogicalExtent::Full,
    price_extent: DrawingPriceExtent::Finite,
    ..shape_spec(DrawingKind::PriceLabel, 75, "price_label", 1)
};
const ANCHORED_TEXT: DrawingToolSpec = DrawingToolSpec {
    logical_extent: DrawingLogicalExtent::Full,
    price_extent: DrawingPriceExtent::Full,
    handles: DrawingHandleMode::None,
    ..text_annotation_spec(DrawingKind::AnchoredText, 76, "anchored_text", 1)
};
const ICON_STAMP: DrawingToolSpec = icon_spec(DrawingKind::IconStamp, 77, "icon_stamp");
const GANN_BOX: DrawingToolSpec = shape_spec(DrawingKind::GannBox, 78, "gann_box", 2);
const GANN_SQUARE: DrawingToolSpec = shape_spec(DrawingKind::GannSquare, 79, "gann_square", 2);
const GANN_SQUARE_FIXED: DrawingToolSpec =
    shape_spec(DrawingKind::GannSquareFixed, 80, "gann_square_fixed", 2);
const GANN_FAN: DrawingToolSpec = DrawingToolSpec {
    logical_extent: DrawingLogicalExtent::Ray,
    price_extent: DrawingPriceExtent::Full,
    ..shape_spec(DrawingKind::GannFan, 81, "gann_fan", 2)
};
const PROJECTION: DrawingToolSpec = shape_spec(DrawingKind::Projection, 82, "projection", 2);
const FORECAST: DrawingToolSpec = shape_spec(DrawingKind::Forecast, 83, "forecast", 2);
const BARS_PATTERN: DrawingToolSpec = shape_spec(DrawingKind::BarsPattern, 84, "bars_pattern", 3);

pub(crate) const DRAWING_TOOL_SPECS: [DrawingToolSpec; 85] = [
    TREND_LINE,
    HORIZONTAL_LINE,
    HORIZONTAL_RAY,
    VERTICAL_LINE,
    RECTANGLE,
    TEXT,
    BRUSH,
    PATH,
    LONG_POSITION,
    SHORT_POSITION,
    FIXED_RANGE_VOLUME_PROFILE,
    ANCHORED_VOLUME_PROFILE,
    ANCHORED_VWAP,
    PRICE_RANGE,
    DATE_RANGE,
    DATE_PRICE_RANGE,
    RAY,
    EXTENDED_LINE,
    INFO_LINE,
    TREND_ANGLE,
    CROSS_LINE,
    ARROW_LINE,
    PARALLEL_CHANNEL,
    REGRESSION_TREND,
    FLAT_TOP_CHANNEL,
    FLAT_BOTTOM_CHANNEL,
    DISJOINT_CHANNEL,
    POLYLINE,
    HIGHLIGHTER,
    ROTATED_RECTANGLE,
    ELLIPSE,
    CIRCLE,
    TRIANGLE,
    ARC,
    CURVE,
    DOUBLE_CURVE,
    FIBONACCI_RETRACEMENT,
    FIBONACCI_EXTENSION,
    FIBONACCI_CHANNEL,
    FIBONACCI_TIME_ZONES,
    FIBONACCI_TREND_TIME,
    FIBONACCI_SPEED_FAN,
    FIBONACCI_SPEED_ARCS,
    FIBONACCI_CIRCLES,
    FIBONACCI_SPIRAL,
    FIBONACCI_WEDGE,
    ANDREWS_PITCHFORK,
    SCHIFF_PITCHFORK,
    MODIFIED_SCHIFF_PITCHFORK,
    INSIDE_PITCHFORK,
    PITCHFAN,
    PATTERN_XABCD,
    PATTERN_CYPHER,
    PATTERN_ABCD,
    PATTERN_HEAD_SHOULDERS,
    PATTERN_TRIANGLE,
    PATTERN_THREE_DRIVES,
    ELLIOTT_IMPULSE,
    ELLIOTT_CORRECTION,
    ELLIOTT_TRIANGLE,
    ELLIOTT_DOUBLE_COMBINATION,
    ELLIOTT_TRIPLE_COMBINATION,
    CYCLIC_LINES,
    TIME_CYCLES,
    SINE_LINE,
    ARROW_MARKER_UP,
    ARROW_MARKER_DOWN,
    ARROW_MARKER_LEFT,
    ARROW_MARKER_RIGHT,
    FLAG_MARK,
    SIGNPOST,
    NOTE,
    COMMENT,
    CALLOUT,
    PRICE_NOTE,
    PRICE_LABEL,
    ANCHORED_TEXT,
    ICON_STAMP,
    GANN_BOX,
    GANN_SQUARE,
    GANN_SQUARE_FIXED,
    GANN_FAN,
    PROJECTION,
    FORECAST,
    BARS_PATTERN,
];

impl DrawingKind {
    /// The measuring tools (price, date, and date-and-price range).
    pub(crate) const fn is_measure(self) -> bool {
        matches!(
            self,
            Self::PriceRange | Self::DateRange | Self::DatePriceRange
        )
    }

    /// Alpha of the area fill painted while `fill_color` is unset: the stroke washed out, lighter
    /// for kinds whose fills repeat (cycles, Gann grids) or band a center line (regression).
    pub(crate) const fn default_fill_alpha(self) -> u8 {
        match self {
            Self::RegressionTrend => 35,
            Self::CyclicLines
            | Self::TimeCycles
            | Self::GannBox
            | Self::GannSquare
            | Self::GannSquareFixed => 24,
            _ => 51,
        }
    }

    pub(crate) const fn spec(self) -> &'static DrawingToolSpec {
        match self {
            Self::TrendLine => &TREND_LINE,
            Self::HorizontalLine => &HORIZONTAL_LINE,
            Self::HorizontalRay => &HORIZONTAL_RAY,
            Self::VerticalLine => &VERTICAL_LINE,
            Self::Rectangle => &RECTANGLE,
            Self::Text => &TEXT,
            Self::Brush => &BRUSH,
            Self::Path => &PATH,
            Self::LongPosition => &LONG_POSITION,
            Self::ShortPosition => &SHORT_POSITION,
            Self::FixedRangeVolumeProfile => &FIXED_RANGE_VOLUME_PROFILE,
            Self::AnchoredVolumeProfile => &ANCHORED_VOLUME_PROFILE,
            Self::AnchoredVwap => &ANCHORED_VWAP,
            Self::PriceRange => &PRICE_RANGE,
            Self::DateRange => &DATE_RANGE,
            Self::DatePriceRange => &DATE_PRICE_RANGE,
            Self::Ray => &RAY,
            Self::ExtendedLine => &EXTENDED_LINE,
            Self::InfoLine => &INFO_LINE,
            Self::TrendAngle => &TREND_ANGLE,
            Self::CrossLine => &CROSS_LINE,
            Self::ArrowLine => &ARROW_LINE,
            Self::ParallelChannel => &PARALLEL_CHANNEL,
            Self::RegressionTrend => &REGRESSION_TREND,
            Self::FlatTopChannel => &FLAT_TOP_CHANNEL,
            Self::FlatBottomChannel => &FLAT_BOTTOM_CHANNEL,
            Self::DisjointChannel => &DISJOINT_CHANNEL,
            Self::Polyline => &POLYLINE,
            Self::Highlighter => &HIGHLIGHTER,
            Self::RotatedRectangle => &ROTATED_RECTANGLE,
            Self::Ellipse => &ELLIPSE,
            Self::Circle => &CIRCLE,
            Self::Triangle => &TRIANGLE,
            Self::Arc => &ARC,
            Self::Curve => &CURVE,
            Self::DoubleCurve => &DOUBLE_CURVE,
            Self::FibonacciRetracement => &FIBONACCI_RETRACEMENT,
            Self::FibonacciExtension => &FIBONACCI_EXTENSION,
            Self::FibonacciChannel => &FIBONACCI_CHANNEL,
            Self::FibonacciTimeZones => &FIBONACCI_TIME_ZONES,
            Self::FibonacciTrendTime => &FIBONACCI_TREND_TIME,
            Self::FibonacciSpeedFan => &FIBONACCI_SPEED_FAN,
            Self::FibonacciSpeedArcs => &FIBONACCI_SPEED_ARCS,
            Self::FibonacciCircles => &FIBONACCI_CIRCLES,
            Self::FibonacciSpiral => &FIBONACCI_SPIRAL,
            Self::FibonacciWedge => &FIBONACCI_WEDGE,
            Self::AndrewsPitchfork => &ANDREWS_PITCHFORK,
            Self::SchiffPitchfork => &SCHIFF_PITCHFORK,
            Self::ModifiedSchiffPitchfork => &MODIFIED_SCHIFF_PITCHFORK,
            Self::InsidePitchfork => &INSIDE_PITCHFORK,
            Self::Pitchfan => &PITCHFAN,
            Self::PatternXabcd => &PATTERN_XABCD,
            Self::PatternCypher => &PATTERN_CYPHER,
            Self::PatternAbcd => &PATTERN_ABCD,
            Self::PatternHeadShoulders => &PATTERN_HEAD_SHOULDERS,
            Self::PatternTriangle => &PATTERN_TRIANGLE,
            Self::PatternThreeDrives => &PATTERN_THREE_DRIVES,
            Self::ElliottImpulse => &ELLIOTT_IMPULSE,
            Self::ElliottCorrection => &ELLIOTT_CORRECTION,
            Self::ElliottTriangle => &ELLIOTT_TRIANGLE,
            Self::ElliottDoubleCombination => &ELLIOTT_DOUBLE_COMBINATION,
            Self::ElliottTripleCombination => &ELLIOTT_TRIPLE_COMBINATION,
            Self::CyclicLines => &CYCLIC_LINES,
            Self::TimeCycles => &TIME_CYCLES,
            Self::SineLine => &SINE_LINE,
            Self::ArrowMarkerUp => &ARROW_MARKER_UP,
            Self::ArrowMarkerDown => &ARROW_MARKER_DOWN,
            Self::ArrowMarkerLeft => &ARROW_MARKER_LEFT,
            Self::ArrowMarkerRight => &ARROW_MARKER_RIGHT,
            Self::FlagMark => &FLAG_MARK,
            Self::Signpost => &SIGNPOST,
            Self::Note => &NOTE,
            Self::Comment => &COMMENT,
            Self::Callout => &CALLOUT,
            Self::PriceNote => &PRICE_NOTE,
            Self::PriceLabel => &PRICE_LABEL,
            Self::AnchoredText => &ANCHORED_TEXT,
            Self::IconStamp => &ICON_STAMP,
            Self::GannBox => &GANN_BOX,
            Self::GannSquare => &GANN_SQUARE,
            Self::GannSquareFixed => &GANN_SQUARE_FIXED,
            Self::GannFan => &GANN_FAN,
            Self::Projection => &PROJECTION,
            Self::Forecast => &FORECAST,
            Self::BarsPattern => &BARS_PATTERN,
        }
    }

    pub(crate) const fn vertex_labels(self) -> Option<&'static [&'static str]> {
        match self {
            Self::PatternXabcd | Self::PatternCypher => Some(&["X", "A", "B", "C", "D"]),
            Self::PatternAbcd => Some(&["A", "B", "C", "D"]),
            Self::PatternHeadShoulders => Some(&["N", "LS", "N", "H", "N", "RS", "N"]),
            Self::PatternTriangle => Some(&["A", "B", "C", "D", "E"]),
            Self::PatternThreeDrives => Some(&["0", "1", "A", "2", "B", "3"]),
            Self::ElliottImpulse => Some(&["0", "1", "2", "3", "4", "5"]),
            Self::ElliottCorrection => Some(&["0", "A", "B", "C"]),
            Self::ElliottTriangle => Some(&["0", "A", "B", "C", "D", "E"]),
            Self::ElliottDoubleCombination => Some(&["0", "W", "X", "Y"]),
            Self::ElliottTripleCombination => Some(&["0", "W", "X", "Y", "X", "Z"]),
            _ => None,
        }
    }

    pub(crate) const fn is_elliott(self) -> bool {
        matches!(
            self,
            Self::ElliottImpulse
                | Self::ElliottCorrection
                | Self::ElliottTriangle
                | Self::ElliottDoubleCombination
                | Self::ElliottTripleCombination
        )
    }

    pub(crate) const fn is_marker(self) -> bool {
        matches!(
            self,
            Self::ArrowMarkerUp
                | Self::ArrowMarkerDown
                | Self::ArrowMarkerLeft
                | Self::ArrowMarkerRight
                | Self::FlagMark
                | Self::Signpost
        )
    }

    /// Icon stamps and the icon-drawn arrow markers carry an editable `icon_size`.
    pub(crate) const fn has_icon_size(self) -> bool {
        matches!(
            self,
            Self::IconStamp
                | Self::ArrowMarkerUp
                | Self::ArrowMarkerDown
                | Self::ArrowMarkerLeft
                | Self::ArrowMarkerRight
        )
    }

    /// Text-carrying annotations edited through the engine text editor, besides the text tool.
    pub(crate) const fn is_text_annotation(self) -> bool {
        matches!(
            self,
            Self::Note | Self::Comment | Self::Callout | Self::Signpost | Self::AnchoredText
        )
    }

    /// Kinds whose box, text, and connector come from the shared annotation layout.
    pub(crate) const fn is_annotation(self) -> bool {
        matches!(
            self,
            Self::Note | Self::Comment | Self::Callout | Self::PriceNote | Self::Signpost
        )
    }

    /// Editable `(price, time)` axes of each defining anchor, for a Coordinates editor. `None`
    /// for variable-length freehand/multi-click paths and the screen-anchored text, whose
    /// position is not a price/time pair.
    pub(crate) fn anchor_axes(self) -> Option<Vec<(bool, bool)>> {
        let spec = self.spec();
        if spec.placement.is_sequence()
            || spec.placement.is_freehand()
            || self == Self::AnchoredText
        {
            return None;
        }
        if matches!(self, Self::LongPosition | Self::ShortPosition) {
            // Entry, target (also the zone's right edge), stop (shares the entry's time).
            return Some(vec![(true, true), (true, true), (true, false)]);
        }
        let axes = match spec.movement_axis {
            DrawingMovementAxis::Both => (true, true),
            DrawingMovementAxis::HorizontalOnly => (false, true),
            DrawingMovementAxis::VerticalOnly => (true, false),
        };
        Some(vec![axes; self.anchor_count()])
    }

    /// Straight two-anchor lines: line caps, middle point and endpoint price labels.
    pub(crate) const fn is_straight_line(self) -> bool {
        matches!(
            self,
            Self::TrendLine
                | Self::Ray
                | Self::ExtendedLine
                | Self::InfoLine
                | Self::TrendAngle
                | Self::ArrowLine
        )
    }

    /// Lines whose text is a line label: it runs along the line's readable axis, defaults to the
    /// line's ink, is typed in place from the selected line's `+ Add text` prompt, and opens a
    /// gap in the stroke when centered on it.
    pub(crate) const fn has_line_text(self) -> bool {
        self.is_straight_line()
            || matches!(
                self,
                Self::HorizontalLine | Self::HorizontalRay | Self::VerticalLine
            )
    }

    /// Drawing labels with a clickable prompt when empty.
    pub(crate) fn has_inline_label(self) -> bool {
        self.has_line_text() || self == Self::Rectangle
    }

    /// Kinds whose text is typed in place on the chart.
    pub(crate) fn edits_text_inline(self) -> bool {
        self == Self::Text || self.is_text_annotation() || self.has_inline_label()
    }

    /// Lines that paint the statistics card selected by `labels`.
    pub(crate) const fn has_stats_card(self) -> bool {
        matches!(
            self,
            Self::TrendLine | Self::Ray | Self::ExtendedLine | Self::InfoLine | Self::ArrowLine
        )
    }

    pub(crate) fn valid_wave_degree(name: &str) -> bool {
        matches!(
            name,
            "subminuette"
                | "minuette"
                | "minute"
                | "minor"
                | "intermediate"
                | "primary"
                | "cycle"
                | "supercycle"
                | "grand_supercycle"
        )
    }
}
