//! Host-neutral chart input controller.
//!
//! Interactive hosts translate platform events into [`PointerInput`], [`WheelSample`] and
//! [`ChartKey`] values and forward them to the `input_*` methods below. The engine owns the
//! complete interaction policy: which chart object a press belongs to, the shared 5 px drag
//! threshold, drag lifecycles, kinetic coasting, click selection, text-edit activation, drawing
//! placement, keyboard bindings, wheel routing, hover promotion, trading-tooltip dwell, and the
//! [`ChartCursor`] the platform should present.
//!
//! Hosts keep only genuine platform duties: event translation, pointer capture, applying the
//! cursor, frame and timer scheduling, menus, and clipboard. A new interaction therefore lands
//! here once and every native host inherits it without wiring.

use super::*;
#[cfg(feature = "complete")]
use crate::general_layout::NetworkDragPhase;
use crate::general_series::GeneralBrushSelection;

/// Manhattan distance before a press becomes a drag (reference CancelClickManhattanDistance).
/// Hosts that arbitrate page scrolling before the engine sees a gesture wait for this distance.
pub const CLICK_SLOP_MANHATTAN: f64 = 5.0;
/// Touch double-tap distance tolerance (CSS px Manhattan): human fingertips rarely land within
/// mouse click slop on two rapid taps.
pub const TOUCH_DOUBLE_TAP_SLOP_MANHATTAN: f64 = 36.0;
/// Fingertip movement tolerance before a tap in dormant touch tracking stops dismissing the
/// crosshair and instead slides it.
const TOUCH_TRACKING_EXIT_SLOP_MANHATTAN: f64 = 8.0;
const DOUBLE_CLICK_WINDOW_MS: f64 = 500.0;
/// A stationary pane touch enters crosshair inspection after this host-clock interval. It matches
/// the platform long-press convention (Android 400 ms), so a finger that rests briefly before a
/// swipe still pans instead of opening the crosshair.
pub const TOUCH_LONG_PRESS_MS: f64 = 400.0;
/// CSS px hit tolerance around a pane boundary.
pub const PANE_SEPARATOR_HIT: f64 = 4.0;
/// Hover dwell before a trading control reveals its action tooltip. The engine owns no clock, so
/// the host wakes it through [`ChartEngine::input_tick`] once this deadline passes.
pub const TRADING_TOOLTIP_DWELL_MS: f64 = 450.0;
/// Host requests retained between drains; the oldest is dropped when a host stops draining.
const MAX_PENDING_INPUT_EVENTS: usize = 32;
/// Keyboard `+`/`-` zoom step around the plot center.
const KEYBOARD_ZOOM_STEP: f64 = 0.5;
/// Share of the plot width one PageUp/PageDown scrolls.
const KEYBOARD_PAGE_FRACTION: f64 = 0.8;
/// Half-span multipliers for one focused price-axis zoom step (5% in, 5% out).
const PRICE_AXIS_KEY_ZOOM_IN: f64 = 0.475;
const PRICE_AXIS_KEY_ZOOM_OUT: f64 = 0.525;
/// CSS px one focused separator key moves the divider.
const SEPARATOR_KEY_STEP: f64 = 10.0;

/// Host-configurable interaction switches (the reference `handleScroll`/`handleScale` family).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InteractionOptions {
    /// Primary drag on empty pane space pans the time scale (and a manual price scale).
    pub pan: bool,
    /// One-finger touch drag pans after the host's page-scroll arbitration.
    pub touch_pan: bool,
    pub wheel_scroll: bool,
    pub wheel_zoom: bool,
    pub pinch_zoom: bool,
    pub wheel_behavior: WheelBehavior,
    /// The wheel over a price axis zooms that scale in `Auto` mode too, not only in `Zoom` mode.
    pub price_axis_wheel_zoom: bool,
    pub axis_double_click_reset_time: bool,
    pub axis_double_click_reset_price: bool,
    pub axis_scale_price: bool,
    pub axis_scale_time: bool,
    /// A released mouse pan coasts with the engine's kinetic model.
    pub kinetic_mouse: bool,
    /// A released touch pan coasts with the same bounded engine kinetic model.
    pub kinetic_touch: bool,
    /// Release the touch crosshair on the same touch end instead of the next stationary tap.
    pub touch_tracking_exit_on_end: bool,
    /// Suppress kinetic coasting and held-key animation when the host requests reduced motion.
    pub reduced_motion: bool,
    pub panes_resize: bool,
}

impl Default for InteractionOptions {
    fn default() -> Self {
        Self {
            pan: true,
            touch_pan: true,
            wheel_scroll: true,
            wheel_zoom: true,
            pinch_zoom: true,
            wheel_behavior: WheelBehavior::Auto,
            price_axis_wheel_zoom: false,
            axis_double_click_reset_time: true,
            axis_double_click_reset_price: true,
            axis_scale_price: true,
            axis_scale_time: true,
            kinetic_mouse: false,
            kinetic_touch: true,
            touch_tracking_exit_on_end: false,
            reduced_motion: false,
            panes_resize: true,
        }
    }
}

impl InteractionOptions {
    fn pan_for(self, device: InputDevice) -> bool {
        if device == InputDevice::Touch {
            self.touch_pan
        } else {
            self.pan
        }
    }

    fn kinetic_for(self, device: InputDevice) -> bool {
        if device == InputDevice::Touch {
            self.kinetic_touch
        } else {
            self.kinetic_mouse
        }
    }
}

/// Semantic pointer feedback. Each host maps it to one platform cursor in one place.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChartCursor {
    #[default]
    Crosshair,
    Default,
    Pointer,
    Text,
    /// Hovering an object that moves freely.
    Move,
    /// Dragging an object or panning the chart.
    Grabbing,
    /// Hovering a line that drags only vertically (trading orders).
    VerticalGrab,
    VerticalGrabbing,
    /// `ns-resize`.
    ResizeVertical,
    /// `ew-resize`.
    ResizeHorizontal,
    /// `nwse-resize`: up-left to down-right.
    ResizeNwse,
    /// `nesw-resize`: up-right to down-left.
    ResizeNesw,
    /// Pane separator (`row-resize`).
    ResizeRow,
    /// A host primitive supplied a platform cursor; the engine chose its priority.
    HostPrimitive,
    /// Bar replay start selection. The engine paints the trim line and scissors badge at the
    /// pointer, so hosts hide the platform cursor where they can.
    Trim,
}

impl ChartCursor {
    /// Map an engine hit-test cursor name to its typed form.
    fn from_hit_name(name: &str) -> Self {
        match name {
            "text" => Self::Text,
            "pointer" => Self::Pointer,
            "move" => Self::Move,
            "ns-resize" => Self::ResizeVertical,
            "ew-resize" => Self::ResizeHorizontal,
            "nwse-resize" => Self::ResizeNwse,
            "nesw-resize" => Self::ResizeNesw,
            _ => Self::Crosshair,
        }
    }
}

/// One primary-button pointer sample in pane coordinates (x from the plot's left edge, y from
/// the chart's top), the same space every engine query uses.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointerInput {
    pub id: u32,
    pub device: InputDevice,
    pub x: f64,
    pub y: f64,
    pub modifiers: InputModifiers,
    /// Host monotonic clock in milliseconds.
    pub timestamp_ms: f64,
}

/// Keys the chart binds. Hosts translate platform key names; the bindings live here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartKey {
    /// Moves the selected drawing one bar left, else pans.
    ArrowLeft,
    /// Moves the selected drawing one bar right, else pans.
    ArrowRight,
    /// Moves the selected drawing up; consumed chart-wide only while a drawing is selected.
    ArrowUp,
    /// Moves the selected drawing down; consumed chart-wide only while a drawing is selected.
    ArrowDown,
    /// Cycles drawing anchors during a focused drawing edit; never consumed chart-wide.
    Tab,
    PageUp,
    PageDown,
    ZoomIn,
    ZoomOut,
    Home,
    End,
    Enter,
    Backspace,
    Delete,
    Escape,
    Undo,
    Redo,
}

/// One chart-wide key binding: a key and the exact modifier set that triggers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChartKeyBinding {
    pub key: ChartKey,
    pub modifiers: InputModifiers,
}

const fn binding(key: ChartKey, shift: bool, control: bool, meta: bool) -> ChartKeyBinding {
    ChartKeyBinding {
        key,
        modifiers: InputModifiers {
            shift,
            control,
            alt: false,
            meta,
        },
    }
}

/// Every chart-wide binding of [`ChartEngine::input_key_down`]. A key pressed with any other
/// modifier set is not the chart's: it is left unconsumed and unprocessed so the host's
/// application shortcuts receive it. Hosts publish this table to keep their own shortcuts off
/// chart keys. Focused-target bindings ([`ChartEngine::input_target_key_down`]) are separate.
pub const CHART_KEY_BINDINGS: &[ChartKeyBinding] = &[
    binding(ChartKey::ArrowLeft, false, false, false),
    binding(ChartKey::ArrowLeft, true, false, false),
    binding(ChartKey::ArrowLeft, false, true, false),
    binding(ChartKey::ArrowRight, false, false, false),
    binding(ChartKey::ArrowRight, true, false, false),
    binding(ChartKey::ArrowRight, false, true, false),
    binding(ChartKey::ArrowUp, false, false, false),
    binding(ChartKey::ArrowUp, true, false, false),
    binding(ChartKey::ArrowDown, false, false, false),
    binding(ChartKey::ArrowDown, true, false, false),
    binding(ChartKey::PageUp, false, false, false),
    binding(ChartKey::PageDown, false, false, false),
    // `+` and `_` need Shift on common layouts.
    binding(ChartKey::ZoomIn, false, false, false),
    binding(ChartKey::ZoomIn, true, false, false),
    binding(ChartKey::ZoomOut, false, false, false),
    binding(ChartKey::ZoomOut, true, false, false),
    binding(ChartKey::Home, false, false, false),
    binding(ChartKey::End, false, false, false),
    binding(ChartKey::Enter, false, false, false),
    binding(ChartKey::Backspace, false, false, false),
    binding(ChartKey::Delete, false, false, false),
    // Escape cancels even while the drawing magnet (Ctrl/Cmd) or straighten (Shift) is held.
    binding(ChartKey::Escape, false, false, false),
    binding(ChartKey::Escape, true, false, false),
    binding(ChartKey::Escape, false, true, false),
    binding(ChartKey::Escape, true, true, false),
    binding(ChartKey::Escape, false, false, true),
    binding(ChartKey::Escape, true, false, true),
    binding(ChartKey::Undo, false, true, false),
    binding(ChartKey::Undo, false, false, true),
    binding(ChartKey::Redo, true, true, false),
    binding(ChartKey::Redo, true, false, true),
];

fn chart_key_bound(key: ChartKey, modifiers: InputModifiers) -> bool {
    CHART_KEY_BINDINGS.contains(&ChartKeyBinding { key, modifiers })
}

/// The chart region under a pane-space point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartRegion {
    Pane,
    PriceAxis {
        pane: usize,
        target: PriceScaleTarget,
    },
    TimeAxis,
    /// The divider below pane `index`.
    Separator(usize),
}

/// A keyboard focus target inside the chart. Accessibility hosts expose these as focusable
/// proxies; the bindings for each live in [`ChartEngine::input_target_key_down`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartFocusTarget {
    PriceAxis {
        pane: usize,
        target: PriceScaleTarget,
    },
    TimeAxis,
    /// The divider below pane `index`.
    Separator(usize),
    Drawing(DrawingId),
    GeneralDatum {
        series: GeneralSeriesId,
        row: usize,
    },
    LayoutDatum {
        series: crate::GeneralLayoutSeriesId,
        element: crate::GeneralLayoutElement,
        row: usize,
    },
}

/// Paint layer of a host primitive hit, lowest first (reference `zOrder`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum HostPrimitiveLayer {
    Bottom,
    Normal,
    Top,
}

/// The best host-owned primitive hit at a hover point. Hosts gather it from their primitive
/// objects; the engine arbitrates it against drawings and series.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostPrimitiveHit {
    /// The owning series of a series primitive; `None` for a pane primitive.
    pub series: Option<SeriesId>,
    pub layer: HostPrimitiveLayer,
    /// The primitive supplied its own platform cursor.
    pub cursor: bool,
}

/// The single winner of hover arbitration at the controller's hover point.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ChartHover {
    #[default]
    None,
    HostPrimitive(HostPrimitiveHit),
    Drawing {
        id: DrawingId,
        /// Engine hit-test cursor name of the hovered part.
        cursor: &'static str,
    },
    Series(SeriesId),
    /// An engine volume-profile indicator (a series primitive, not an output series).
    VolumeProfile(NativePrimitiveId),
    /// A painted bar of an engine depth profile.
    DepthProfile(u64),
    /// A general-series item; read it through [`ChartEngine::general_hovered_hit`].
    General,
    /// An axis-free layout item; read it through [`ChartEngine::general_layout_hovered_hit`].
    Layout,
}

/// A secondary click resolved by the engine. Menus, clipboard, and order UI stay host-owned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChartContextMenu {
    pub x: f64,
    pub y: f64,
    pub region: ChartRegion,
    /// Pane context for a pane click; `None` over chrome or outside the plot.
    pub context: Option<ChartContext>,
}

/// Work the host performs on the chart's behalf after input.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ChartInputEvent {
    ContextMenu(ChartContextMenu),
    /// Notify pane click subscribers after the engine has applied the click.
    Click {
        x: f64,
        y: f64,
    },
    /// Notify pane double-click subscribers after the engine has applied the action.
    DoubleClick {
        x: f64,
        y: f64,
    },
    /// Open the platform text-entry surface for an engine-owned editing session.
    TextEditorOpened(DrawingId),
    /// A double-click on a selected drawing that opened no text editor: the host shows that
    /// drawing's settings surface.
    DrawingSettingsRequested(DrawingId),
    /// The host must notify crosshair subscribers that a keyboard cancel cleared hover.
    CrosshairLeft,
    /// A drawing tool committed a drawing. One-shot tools are already disarmed.
    DrawingCreated(DrawingId),
    /// Delete was pressed on a selected series the engine does not own (a host-installed series or
    /// an external study). The host decides how its own objects are removed.
    RemoveSeries(SeriesId),
    /// Delete removed an engine-owned indicator binding, named by its binding id (its first
    /// output). The engine has already removed every output and recorded the removal as one
    /// undo step; hosts that keep state for that binding drop it.
    IndicatorRemoved(SeriesId),
    /// Delete removed an engine-owned volume-profile indicator and recorded it as one undo step;
    /// hosts that keep its handle drop it.
    VolumeProfileRemoved(NativePrimitiveId),
    /// An undo or redo step changed indicators or host edits. Drain the effects through
    /// [`ChartEngine::take_history_changes`].
    HistoryChanged,
    /// Delta-tooltip comparison state changed; the host notifies its range subscribers.
    DeltaTooltipChanged,
    /// A committed or cancelled general brush gesture changed its semantic range.
    GeneralBrushChanged,
    /// A click on the engine-drawn general legend toggled a series' visibility.
    GeneralLegendChanged,
    /// A separator drag or focused separator key changed pane heights. Hosts that persist pane
    /// heights read them again through [`ChartEngine::pane_height_share`].
    PanesResized,
    /// Bar replay phase, clock, speed, or step changed; read it through
    /// [`ChartEngine::replay_state`].
    ReplayChanged,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PressMode {
    /// Pane press that becomes a pan at the drag threshold.
    Pane {
        price_pan: Option<(usize, PriceScaleTarget)>,
        panning: bool,
    },
    TimeAxis,
    PriceAxis {
        pane: usize,
        target: PriceScaleTarget,
    },
    Separator {
        index: usize,
        grab_offset_y: f64,
    },
    Measure,
    Trading {
        dragging: bool,
    },
    Alert,
    AlertLine,
    DrawingCreation {
        capture: bool,
        committed_on_press: bool,
    },
    DrawingDrag,
    /// A Ctrl/⌘ press on empty pane space: dragging draws a selection box that selects every
    /// drawing it touches on release; a release without movement is an ordinary click.
    DrawingMarquee,
    TouchTracking,
    DeltaTooltip,
    GeneralBrush,
    GeneralLegend {
        target: crate::general_legend::GeneralLegendTarget,
    },
    /// A press inside the label being edited; the typing session keeps it.
    TextEditor,
    /// A press with no gesture: inert chrome or an already-handled double-click.
    Inert,
    /// A touch press while a non-freehand drawing tool is armed: the finger only aims the
    /// visible reticle by its own delta, and a tap commits the next anchor at the reticle,
    /// never under the finger (TradingView mobile placement).
    TouchReticle,
    /// A press on a network node: past the drag threshold it moves the node and pins it where
    /// it is released; without movement it is a click.
    #[cfg(feature = "complete")]
    NetworkNode {
        series: crate::GeneralLayoutSeriesId,
        row: usize,
        dragging: bool,
    },
    /// A press on empty network space: past the drag threshold it pans the network view from
    /// `before`; without movement it is a click.
    #[cfg(feature = "complete")]
    NetworkPan {
        series: crate::GeneralLayoutSeriesId,
        before: crate::NetworkView,
        panning: bool,
    },
    /// A press inside a map: past the drag threshold it pans the view of the map pane that
    /// `owner` belongs to from `before`; without movement it is a click.
    #[cfg(feature = "complete")]
    MapPan {
        owner: crate::GeneralLayoutSeriesId,
        before: crate::MapView,
        panning: bool,
    },
    /// A press inside a 3D plot: past the drag threshold it orbits the camera of the pane that
    /// `owner` belongs to from `before`; without movement it is a click.
    #[cfg(feature = "complete")]
    Orbit3d {
        owner: crate::GeneralLayoutSeriesId,
        before: crate::Camera3d,
        orbiting: bool,
    },
}

impl PressMode {
    const fn target(self) -> InputTarget {
        match self {
            Self::TimeAxis => InputTarget::TimeAxis,
            Self::PriceAxis { .. } => InputTarget::PriceAxis,
            Self::Separator { .. } => InputTarget::Separator,
            Self::Trading { .. } => InputTarget::Trading,
            Self::Alert | Self::AlertLine => InputTarget::Alert,
            Self::Measure
            | Self::DrawingCreation { .. }
            | Self::DrawingDrag
            | Self::DrawingMarquee
            | Self::TextEditor
            | Self::TouchReticle => InputTarget::Drawing,
            Self::Pane { .. }
            | Self::TouchTracking
            | Self::DeltaTooltip
            | Self::GeneralBrush
            | Self::GeneralLegend { .. }
            | Self::Inert => InputTarget::Pane,
            #[cfg(feature = "complete")]
            Self::NetworkNode { .. }
            | Self::NetworkPan { .. }
            | Self::MapPan { .. }
            | Self::Orbit3d { .. } => InputTarget::Pane,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Press {
    id: u32,
    mode: PressMode,
    /// A touch press never hovers: its pane tap or pan shows no crosshair until a long press.
    touch: bool,
    double_candidate: bool,
    start: (f64, f64),
    moved: bool,
    /// The drawing selected when the press began: a selected text drawing opens its editor on
    /// the next click (two-step select-then-type).
    text_press_selected: Option<DrawingId>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct KeyboardPan {
    key: ChartKey,
    delta: f64,
}

/// A held chart-wide arrow moving the selected drawing. Auto-repeat steps apply live and the whole
/// hold commits as one undo entry on release.
#[derive(Clone, Debug)]
struct KeyboardNudge {
    key: ChartKey,
    before: Drawing,
}

/// A keyboard drawing edit: every nudge applies live, and the whole edit commits as one undo entry
/// or cancels back to `before`.
#[derive(Clone, Debug)]
struct DrawingEditSession {
    before: Drawing,
    anchor: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct TouchTracking {
    anchor: (f64, f64),
    base_anchor: (f64, f64),
    start: (f64, f64),
    active_id: Option<u32>,
    exit_on_release: bool,
}

/// Runtime-only input state. Never persisted; [`ChartEngine::input_cancel`] resets gestures.
#[derive(Default)]
pub(crate) struct InputController {
    options: InteractionOptions,
    resolver: GestureResolver,
    press: Option<Press>,
    general_brush_axis: Option<String>,
    general_brush_dimension: Option<AxisDimension>,
    general_brush_before: Option<Option<GeneralBrushSelection>>,
    last_click: Option<(f64, f64, f64)>,
    pointer: Option<(f64, f64)>,
    modifiers: InputModifiers,
    cursor: ChartCursor,
    host_primitive_cursor: bool,
    kinetic_active: bool,
    keyboard_pan: Option<KeyboardPan>,
    keyboard_nudge: Option<KeyboardNudge>,
    /// Newest captured freehand sample since the last frame. Native platforms may deliver motion
    /// at device cadence (Wayland: per HID report); the stroke samples display cadence instead.
    pending_capture: Option<(f64, f64, DrawingModifiers)>,
    tooltip_deadline_ms: Option<f64>,
    touch_longpress_deadline_ms: Option<f64>,
    touch_tracking: Option<TouchTracking>,
    /// The reticle position when the current touch drawing press began; the drag moves the
    /// reticle by the finger's delta from this base instead of jumping to the finger.
    touch_reticle_base: Option<(f64, f64)>,
    hover: ChartHover,
    /// Device of the newest pointer sample; touch placement paints the drawing reticle.
    device: InputDevice,
    /// The pointer crosshair was published to linked charts, so leaving must clear it there.
    crosshair_published: bool,
    drawing_edit: Option<DrawingEditSession>,
    events: VecDeque<ChartInputEvent>,
    /// Input changed chart state since the last prepared frame.
    frame_dirty: bool,
    /// Input changed pane geometry (a separator drag) since the last prepared frame.
    layout_dirty: bool,
    /// The keyboard-focused datum whose tooltip Escape dismissed (WCAG 1.4.13). Moving focus
    /// to another datum or clearing focus shows the tooltip again.
    dismissed_focus_tooltip: Option<FocusTooltipKey>,
}

/// The keyboard-focused datum a focus tooltip describes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FocusTooltipKey {
    General(crate::GeneralSeriesId, usize),
    Layout(crate::GeneralLayoutHit),
}

impl InputController {
    /// Consume `(frame, layout)` invalidation recorded by input since the last prepared frame.
    pub(crate) fn take_frame_invalidation(&mut self) -> (bool, bool) {
        (
            std::mem::take(&mut self.frame_dirty),
            std::mem::take(&mut self.layout_dirty),
        )
    }
}

const fn drawing_modifiers(modifiers: InputModifiers) -> DrawingModifiers {
    DrawingModifiers {
        magnet: modifiers.control || modifiers.meta,
        straighten: modifiers.shift,
    }
}

impl ChartEngine {
    // --- configuration and host-facing state ---

    pub fn interaction_options(&self) -> InteractionOptions {
        self.input.options
    }

    pub fn set_interaction_options(&mut self, options: InteractionOptions) {
        if options.reduced_motion && !self.input.options.reduced_motion {
            self.stop_input_motion();
        }
        self.input.options = options;
        #[cfg(feature = "complete")]
        self.settle_network_simulations();
    }

    /// Arm an existing Cartesian general axis for mouse and single-touch range brushing.
    /// The axis is configuration; the semantic range remains transient chart state.
    pub fn set_general_brush_input_axis(
        &mut self,
        axis_id: Option<&str>,
    ) -> Result<(), ChartError> {
        let next = if let Some(id) = axis_id {
            let axis = self.general_axis(id).ok_or_else(|| {
                ChartError::new(
                    ErrorCode::InvalidHandle,
                    "general brush input axis is stale",
                )
            })?;
            if !matches!(axis.dimension(), AxisDimension::X | AxisDimension::Y)
                || self.general_series.is_none()
            {
                return Err(ChartError::new(
                    ErrorCode::InvalidOptions,
                    "general brush input requires a Cartesian axis and general series",
                ));
            }
            Some((id.to_owned(), axis.dimension()))
        } else {
            None
        };
        if self
            .input
            .press
            .is_some_and(|press| press.mode == PressMode::GeneralBrush)
        {
            self.abandon_press();
        }
        self.input.general_brush_axis = next.as_ref().map(|(id, _)| id.clone());
        self.input.general_brush_dimension = next.map(|(_, dimension)| dimension);
        self.refresh_input_cursor();
        Ok(())
    }

    pub(crate) fn disarm_general_brush_input_for_axis(&mut self, axis_id: &str) {
        if self.input.general_brush_axis.as_deref() == Some(axis_id) {
            self.set_general_brush_input_axis(None)
                .expect("disarming a brush axis cannot fail");
        }
    }

    fn update_input_general_brush(&mut self, start: (f64, f64), end: (f64, f64)) {
        let Some(axis_id) = self.input.general_brush_axis.take() else {
            return;
        };
        let coordinate = |point: (f64, f64)| match self.input.general_brush_dimension {
            Some(AxisDimension::X) => point.0,
            _ => point.1,
        };
        let from = coordinate(start);
        let to = coordinate(end);
        let result = self.update_general_brush_from_pixels(&axis_id, from, to);
        self.input.general_brush_axis = Some(axis_id);
        if result.is_err() {
            // Axis removal or an invalid transform during a drag cancels the gesture and restores
            // the preceding semantic range; the next press may be rearmed against a live axis.
            if let Some(prior) = self.input.general_brush_before.take()
                && self.restore_general_brush_state(prior)
            {
                self.push_input_event(ChartInputEvent::GeneralBrushChanged);
            }
            self.abandon_press();
            self.input.general_brush_axis = None;
            self.input.general_brush_dimension = None;
        }
    }

    fn general_brush_input_active_at(&self, y: f64) -> bool {
        self.input.general_brush_axis.as_deref().is_some_and(|id| {
            self.general_axis(id).is_some_and(|axis| {
                self.pane_index_for_id(axis.pane_id()) == Some(self.pane_index_at_y(y))
            })
        })
    }

    /// The cursor the platform should present for the current pointer state.
    pub fn input_cursor(&self) -> ChartCursor {
        self.input.cursor
    }

    /// Release every hover promotion without moving the crosshair.
    pub fn clear_hover(&mut self) {
        self.input.host_primitive_cursor = false;
        self.input.hover = ChartHover::None;
        self.set_hovered_series(None);
        self.set_hovered_volume_profile(None);
        self.set_hovered_depth_profile(None);
        self.set_hovered_text(None);
        self.set_hovered_drawing(None);
        self.clear_general_hover();
        self.clear_general_layout_hover();
        if self.clear_trading_hover() {
            self.input.tooltip_deadline_ms = None;
        }
        self.clear_alert_hover();
        self.refresh_input_cursor();
    }

    /// Whether a held pane touch may yield to the browser page's scroll direction. Other chart
    /// targets and an active tracking gesture retain the touch regardless of page policy.
    pub fn input_touch_page_scroll_candidate(&self, id: u32) -> bool {
        self.input
            .press
            .is_some_and(|press| press.id == id && matches!(press.mode, PressMode::Pane { .. }))
    }

    /// Drain host requests produced by input since the last drain.
    pub fn take_input_events(&mut self) -> Vec<ChartInputEvent> {
        self.input.events.drain(..).collect()
    }

    /// Whether the next prepared frame would rebuild: input, layout, axis, or any layer changed
    /// since the last prepared frame. Hosts render after input only while this holds.
    pub fn frame_pending(&self) -> bool {
        self.input.frame_dirty
            || self.input.layout_dirty
            || self.input.pending_capture.is_some()
            || self.frame_invalidated_since_prepare()
            || self.frame_requires_layout()
            || self.frame_requires_axis()
    }

    /// The current hover winner at the controller's hover point.
    pub fn input_hover(&self) -> ChartHover {
        self.input.hover
    }

    /// Re-run hover arbitration at `(x, y)` with the host's best primitive hit there. Hosts with
    /// their own primitive objects call this after input when a primitive hit exists; the engine
    /// already resolved every built-in candidate for the same point.
    pub fn resolve_pointer_hover(
        &mut self,
        x: f64,
        y: f64,
        primitive: Option<HostPrimitiveHit>,
    ) -> ChartHover {
        if self.replay_selecting() {
            return ChartHover::None;
        }
        let hover = self.arbitrate_hover(x, y, primitive);
        self.input.hover = hover;
        self.input.host_primitive_cursor =
            matches!(hover, ChartHover::HostPrimitive(hit) if hit.cursor);
        self.refresh_input_cursor();
        hover
    }

    /// The open keyboard drawing edit: the drawing and its focused anchor (`None` moves the whole
    /// drawing).
    pub fn drawing_edit_session(&self) -> Option<(DrawingId, Option<usize>)> {
        self.input
            .drawing_edit
            .as_ref()
            .map(|session| (session.before.id, session.anchor))
    }

    /// Whether an input-owned animation (kinetic coast, held keyboard pan, animated scroll) needs
    /// another frame. Hosts request animation frames only while this holds.
    pub fn input_animating(&self) -> bool {
        self.input.kinetic_active
            || self.keyboard_scroll_active()
            || self.scroll_animation_active()
            || self.general_simulation_active()
    }

    /// Earliest host-clock time at which [`Self::input_tick`] has deferred work, if any.
    pub fn input_wake_deadline_ms(&self) -> Option<f64> {
        [
            self.input.tooltip_deadline_ms,
            self.input.touch_longpress_deadline_ms,
            self.drawing_text_caret_deadline_ms(),
            self.replay_wake_deadline_ms(),
        ]
        .into_iter()
        .flatten()
        .reduce(f64::min)
    }

    /// Advance time-driven input state: animations, the trading-tooltip dwell, the painted text
    /// caret's blink, and bar replay playback. Hosts call this
    /// once per prepared frame and when a wake deadline passes. Returns whether state changed.
    pub fn input_tick(&mut self, now_ms: f64) -> bool {
        self.publishing_time_range(|chart| chart.handle_input_tick(now_ms))
    }

    /// Runs one input handler and publishes the visible time range for linked charts when the
    /// handler moved it. Only user input publishes: a range the host set, a data load or a
    /// linked chart's range never does, so linked charts cannot echo each other.
    fn publishing_time_range<R>(&mut self, handle: impl FnOnce(&mut Self) -> R) -> R {
        let before = self.visible_logical_range();
        let result = handle(self);
        self.publish_user_time_range(before);
        result
    }

    fn handle_input_tick(&mut self, now_ms: f64) -> bool {
        let mut changed = false;
        if self.input.kinetic_active {
            if self.kinetic_finished(now_ms) {
                self.time_scale_end_scroll();
                self.kinetic_stop();
                self.input.kinetic_active = false;
            } else if let Some(position) = self.kinetic_position(now_ms) {
                self.scroll_to_position(position);
            }
            changed = true;
        }
        if self.keyboard_scroll_active() {
            self.keyboard_scroll_tick(now_ms);
            changed = true;
        }
        if self.scroll_animation_active() {
            self.scroll_animation_tick(now_ms);
            changed = true;
        }
        if self
            .input
            .tooltip_deadline_ms
            .is_some_and(|deadline| now_ms >= deadline)
        {
            self.input.tooltip_deadline_ms = None;
            changed |= self.arm_trading_tooltip();
        }
        if self
            .input
            .touch_longpress_deadline_ms
            .is_some_and(|deadline| now_ms >= deadline)
        {
            self.input.touch_longpress_deadline_ms = None;
            changed |= self.arm_touch_tracking();
        }
        changed |= self.tick_drawing_text_caret(now_ms);
        changed |= self.tick_replay(now_ms);
        #[cfg(feature = "complete")]
        {
            changed |= self.advance_network_simulations(1, now_ms);
        }
        if changed {
            self.input.frame_dirty = true;
        }
        changed
    }

    fn note_input_device(&mut self, device: InputDevice) {
        if self.input.device != device {
            self.input.device = device;
            // The touch drawing reticle recolors the crosshair lines and axis tags.
            self.invalidate_frame_overlay();
            self.invalidate_frame_axis();
        }
    }

    /// Whether the crosshair paints as the touch drawing reticle: accent lines, accent axis tags,
    /// and a dot at the point the next anchor or stroke sample lands on.
    pub(crate) fn touch_drawing_reticle(&self) -> bool {
        self.input.device == InputDevice::Touch
            && (self.active_drawing_tool().is_some()
                || self.pending_drawing().is_some()
                || self.brush_capture().is_some())
    }

    /// The point the next touch drawing anchor lands on: the visible reticle, or the center
    /// of the tool's pane before the reticle first appears.
    fn touch_reticle_position(&self) -> (f64, f64) {
        if let Some(crosshair) = self.crosshair {
            return crosshair;
        }
        let pane = self.active_drawing_tool_pane().unwrap_or(0);
        let (top, height) = self
            .panes
            .get(pane)
            .map_or((0.0, self.pane_h), |pane| (pane.top, pane.height));
        (self.pane_w * 0.5, top + height * 0.5)
    }

    /// Touch has no hover, so an armed tool shows the drawing reticle at once and disarming
    /// hides it again: touch placement must never happen at an invisible point. No-ops for
    /// mouse and pen, whose hover already shows where the anchor lands.
    pub(crate) fn sync_touch_drawing_reticle(&mut self) {
        if self.input.device != InputDevice::Touch {
            return;
        }
        if self.active_drawing_tool().is_some() {
            let (x, y) = self.touch_reticle_position();
            self.set_crosshair_at(x, y);
        } else {
            self.clear_crosshair_at();
        }
        self.invalidate_frame_overlay();
        self.invalidate_frame_axis();
    }

    /// Hover after a touch release: the reticle stays while a tool is armed or a creation is
    /// pending, so the next tap commits at the point the user can still see.
    fn finish_touch_release_hover(&mut self, x: f64, y: f64, now_ms: f64) {
        if self.touch_drawing_reticle() {
            let (rx, ry) = self.touch_reticle_position();
            self.input.pointer = Some((rx, ry));
            self.refresh_pointer_hover(rx, ry, now_ms);
        } else {
            self.refresh_pointer_hover(x, y, now_ms);
            self.input.pointer = None;
            self.clear_pointer_hover();
        }
    }

    fn arm_touch_tracking(&mut self) -> bool {
        let Some(press) = self.input.press.as_mut() else {
            return false;
        };
        if !matches!(press.mode, PressMode::Pane { panning: false, .. }) || press.moved {
            return false;
        }
        let update = self.input.resolver.long_press(press.id);
        if update.kind != GestureUpdateKind::LongPress {
            return false;
        }
        let anchor = press.start;
        press.mode = PressMode::TouchTracking;
        press.moved = true;
        self.input.last_click = None;
        self.input.touch_tracking = Some(TouchTracking {
            anchor,
            base_anchor: anchor,
            start: anchor,
            active_id: Some(press.id),
            exit_on_release: false,
        });
        self.refresh_pointer_hover(anchor.0, anchor.1, 0.0);
        true
    }

    /// Forward the newest coalesced captured-drawing sample. Frame construction calls this
    /// itself, once per prepared frame; a host may call it earlier to learn whether the sample
    /// changed anything before scheduling a frame.
    pub fn flush_coalesced_input(&mut self) -> bool {
        let Some((x, y, modifiers)) = self.input.pending_capture.take() else {
            return false;
        };
        let changed = self
            .drawing_tool_pointer_move(x, y, modifiers, true)
            .changed;
        self.input.frame_dirty |= changed;
        changed
    }

    /// Resolve the chart region under a pane-space point.
    pub fn region_at(&self, x: f64, y: f64) -> ChartRegion {
        self.region_at_with_profile(x, y, HitProfile::PRECISION)
    }

    fn region_at_with_profile(&self, x: f64, y: f64, profile: HitProfile) -> ChartRegion {
        if let Some(index) = self.pane_separator_at(y, profile.separator_tolerance) {
            return ChartRegion::Separator(index);
        }
        if y > self.pane_h {
            return ChartRegion::TimeAxis;
        }
        let pane = self.pane_index_at_y(y);
        if let Some(target) = self.price_axis_target_at(pane, x) {
            return ChartRegion::PriceAxis { pane, target };
        }
        ChartRegion::Pane
    }

    /// Scroll to the configured real-time edge, keeping the chart's configured right offset.
    pub fn scroll_to_latest(&mut self) {
        let offset = self.time_scale.options().right_offset;
        self.scroll_to_position(offset);
    }

    /// Whether the newest bar sits at the configured real-time edge.
    pub fn is_at_latest(&self) -> bool {
        (self.scroll_position() - self.time_scale.options().right_offset).abs() < f64::EPSILON
    }

    // --- pointer ---

    /// Primary-button press. `click_count` is the platform's multi-click count.
    pub fn input_pointer_down(&mut self, input: PointerInput, click_count: u32) {
        self.publishing_time_range(|chart| chart.handle_pointer_down(input, click_count));
    }

    fn handle_pointer_down(&mut self, input: PointerInput, click_count: u32) {
        self.note_input_device(input.device);
        // A pinch has exactly two members. After its primary leaves, ignore new touches until
        // the remaining member lifts too; it cannot silently become a fresh press.
        if input.device == InputDevice::Touch
            && self.input.press.is_none()
            && self.input.resolver.active_pointer_count() > 0
        {
            return;
        }
        if input.device == InputDevice::Touch
            && self.input.press.is_some_and(|press| press.id != input.id)
        {
            let update = self
                .input
                .resolver
                .pointer_down(Self::mouse_sample(input, InputTarget::Pane));
            if update.kind == GestureUpdateKind::PinchStarted {
                self.abandon_press_state();
                self.input.touch_longpress_deadline_ms = None;
                self.input.last_click = None;
                self.input.pointer = Some((update.x, update.y));
                self.input.frame_dirty = true;
                self.clear_pointer_hover();
                self.refresh_input_cursor();
            }
            return;
        }
        if self.input.press.is_some_and(|press| press.id != input.id) {
            return;
        }
        let (x, y) = (input.x, input.y);
        if input.device == InputDevice::Touch {
            if let Some(mut tracking) = self
                .input
                .touch_tracking
                .filter(|state| state.active_id.is_none())
            {
                if self.touch_drawing_reticle() {
                    // A tool armed over a dormant inspection session: this touch aims the
                    // drawing reticle instead of resuming tracking.
                    self.input.touch_tracking = None;
                } else if self.active_drawing_tool().is_none()
                    && self.alert_create_hit_at_with_profile(x, y, HitProfile::TOUCH)
                {
                    // Tapping the visible crosshair "+" action chip during dormant touch tracking
                    // activates alert creation instead of swallowing the tap to dismiss tracking.
                } else {
                    self.stop_input_motion();
                    self.input
                        .resolver
                        .pointer_down(Self::mouse_sample(input, InputTarget::Pane));
                    self.input.resolver.long_press(input.id);
                    tracking.base_anchor = tracking.anchor;
                    tracking.start = (x, y);
                    tracking.active_id = Some(input.id);
                    tracking.exit_on_release = true;
                    self.input.touch_tracking = Some(tracking);
                    self.input.press = Some(Press {
                        id: input.id,
                        mode: PressMode::TouchTracking,
                        touch: true,
                        double_candidate: false,
                        start: (x, y),
                        moved: true,
                        text_press_selected: None,
                    });
                    self.input.pointer = Some((x, y));
                    self.input.last_click = None;
                    self.input.frame_dirty = true;
                    self.refresh_input_cursor();
                    return;
                }
            }
        } else {
            self.input.touch_tracking = None;
        }
        self.input.pointer = Some((x, y));
        self.input.modifiers = input.modifiers;
        self.input.tooltip_deadline_ms = None;
        self.input.frame_dirty = true;
        self.end_press_without_commit();
        self.stop_input_motion();
        self.commit_drawing_edit_session();

        let text_press_selected = self.selected_drawing();
        let press = |mode, double_candidate| Press {
            id: input.id,
            mode,
            touch: input.device == InputDevice::Touch,
            double_candidate,
            start: (x, y),
            moved: false,
            text_press_selected,
        };
        if self.drawing_text_edit().is_some() {
            if self.point_on_edited_text(x, y) {
                self.drawing_text_edit_caret_at(x, y);
                self.input.press = Some(press(PressMode::TextEditor, false));
                self.refresh_input_cursor();
                return;
            }
            self.commit_drawing_text_edit();
        }
        self.apply_input_magnet();

        let region = self.region_at_with_profile(x, y, HitProfile::for_device(input.device));
        let sequence_or_idle =
            self.active_drawing_tool().is_none() || self.drawing_tool_sequence_active();
        let double_slop = if input.device == InputDevice::Touch {
            TOUCH_DOUBLE_TAP_SLOP_MANHATTAN
        } else {
            CLICK_SLOP_MANHATTAN
        };
        let repeated = self
            .input
            .last_click
            .is_some_and(|(last_x, last_y, last_ms)| {
                input.timestamp_ms > 0.0
                    && last_ms > 0.0
                    && (0.0..=DOUBLE_CLICK_WINDOW_MS).contains(&(input.timestamp_ms - last_ms))
                    && (x - last_x).abs() + (y - last_y).abs() < double_slop
            });
        if click_count >= 2 || repeated {
            self.input.last_click = None;
        }
        let mode = self.begin_press(region, input);
        self.input
            .resolver
            .pointer_down(Self::mouse_sample(input, mode.target()));
        self.input.press = Some(press(
            mode,
            (click_count >= 2 || repeated)
                && sequence_or_idle
                && !matches!(
                    mode,
                    PressMode::GeneralBrush | PressMode::GeneralLegend { .. }
                ),
        ));
        self.input.touch_longpress_deadline_ms = (input.device == InputDevice::Touch
            && matches!(mode, PressMode::Pane { .. })
            && input.timestamp_ms.is_finite())
        .then_some(input.timestamp_ms + TOUCH_LONG_PRESS_MS);
        if matches!(mode, PressMode::Separator { .. }) {
            self.clear_pointer_hover();
        } else if mode == PressMode::TouchReticle {
            // The reticle, not the finger, is the drawing position.
            let (rx, ry) = self.touch_reticle_position();
            self.refresh_pointer_hover(rx, ry, input.timestamp_ms);
        } else {
            self.refresh_pointer_hover(x, y, input.timestamp_ms);
        }
        self.refresh_input_cursor();
    }

    /// Pointer motion. `primary_pressed` reports whether the primary button is held.
    pub fn input_pointer_move(&mut self, input: PointerInput, primary_pressed: bool) {
        self.publishing_time_range(|chart| chart.handle_pointer_move(input, primary_pressed));
    }

    fn handle_pointer_move(&mut self, input: PointerInput, primary_pressed: bool) {
        self.note_input_device(input.device);
        if input.device == InputDevice::Touch
            && self.input.resolver.state() == GestureState::Pinching
        {
            if !self.input.resolver.contains_pointer(input.id) {
                return;
            }
            let update = self
                .input
                .resolver
                .pointer_move(Self::mouse_sample(input, InputTarget::Pane));
            if update.kind == GestureUpdateKind::PinchMoved {
                self.input.pointer = Some((update.x, update.y));
                self.input_pinch(update.x, update.y, update.scale_delta, input.timestamp_ms);
            }
            self.update_touch_delta_tooltip();
            return;
        }
        if self.input.press.is_some_and(|press| press.id != input.id) {
            return;
        }
        // A finger without an active press or tracking session (e.g., the remaining finger after
        // lifting the primary finger during a pinch, or a rejected extra touch) must never produce
        // a phantom touch hover crosshair.
        if input.device == InputDevice::Touch
            && self.input.press.is_none()
            && self.input.touch_tracking.is_none()
        {
            return;
        }
        let (x, y) = (input.x, input.y);
        self.input.pointer = Some((x, y));
        self.input.modifiers = input.modifiers;
        // Plain hover changes only state whose setters invalidate the frame themselves, so an
        // identical hover sample leaves the prepared frame valid. Gestures and armed tools may
        // mutate geometry through paths without that bookkeeping and always rebuild.
        if self.input.press.is_some()
            || self.measure_active()
            || self.active_drawing_tool().is_some()
        {
            self.input.frame_dirty = true;
        }
        // Motion with the button already up means the release happened where the host could not
        // see it. Like lost pointer capture, that abandons the gesture; the move is then a hover.
        if !primary_pressed && self.input.press.is_some() {
            self.abandon_press();
        }
        let target = self
            .input
            .press
            .map_or(InputTarget::Pane, |press| press.mode.target());
        let update = self
            .input
            .resolver
            .pointer_move(Self::mouse_sample(input, target));
        if input.device == InputDevice::Touch {
            self.update_touch_delta_tooltip();
        } else if self.delta_tooltip_mouse_move(x) {
            self.note_delta_tooltip_changed();
        }
        self.apply_input_magnet();
        let modifiers = drawing_modifiers(input.modifiers);
        if let Some(press) = self.input.press.as_mut() {
            press.moved |=
                (x - press.start.0).abs() + (y - press.start.1).abs() >= CLICK_SLOP_MANHATTAN;
            if input.device == InputDevice::Touch && press.moved {
                self.input.touch_longpress_deadline_ms = None;
            }
        }
        if matches!(
            self.input.press.map(|press| press.mode),
            Some(PressMode::TouchTracking)
        ) {
            if let Some(mut tracking) = self
                .input
                .touch_tracking
                .filter(|state| state.active_id == Some(input.id))
            {
                if (x - tracking.start.0).abs() + (y - tracking.start.1).abs()
                    >= TOUCH_TRACKING_EXIT_SLOP_MANHATTAN
                {
                    tracking.exit_on_release = false;
                }
                tracking.anchor = (
                    (tracking.base_anchor.0 + x - tracking.start.0).clamp(0.0, self.pane_w),
                    (tracking.base_anchor.1 + y - tracking.start.1).clamp(0.0, self.pane_h),
                );
                self.input.touch_tracking = Some(tracking);
                self.refresh_pointer_hover(
                    tracking.anchor.0,
                    tracking.anchor.1,
                    input.timestamp_ms,
                );
                self.refresh_input_cursor();
            }
            return;
        }
        if let Some(press) = self.input.press
            && press.mode == PressMode::TouchReticle
        {
            if let Some(base) = self.input.touch_reticle_base {
                // Aim the reticle by the finger's delta; it stays visible beside the finger
                // and the pending preview follows it.
                let reticle = (
                    (base.0 + x - press.start.0).clamp(0.0, self.pane_w.max(0.0)),
                    (base.1 + y - press.start.1).clamp(0.0, self.pane_h.max(0.0)),
                );
                self.input.pointer = Some(reticle);
                self.drawing_tool_pointer_move(reticle.0, reticle.1, modifiers, false);
                self.refresh_pointer_hover(reticle.0, reticle.1, input.timestamp_ms);
                self.refresh_input_cursor();
            }
            return;
        }
        // A live measure follows with or without a held button: press-drag-release and
        // click-move-click both measure.
        if self.measure_active() {
            self.measure_pointer_move(x, y, modifiers);
        }
        let dragging = matches!(
            update.kind,
            GestureUpdateKind::DragStarted | GestureUpdateKind::DragMoved
        );
        match self.input.press.map(|press| press.mode) {
            // Axis sessions snapshot on press but mutate only once the shared threshold is crossed.
            Some(PressMode::TimeAxis) => {
                if dragging {
                    self.time_axis_scale_to(x);
                }
                self.refresh_input_cursor();
                return;
            }
            Some(PressMode::PriceAxis { pane, target }) => {
                if dragging {
                    self.price_axis_scale_to(pane, target, y);
                }
                self.refresh_input_cursor();
                return;
            }
            Some(PressMode::Separator {
                index,
                grab_offset_y,
            }) => {
                if dragging && let Some(pane_below) = self.panes.get(index + 1) {
                    let delta = y - grab_offset_y - pane_below.top;
                    self.drag_pane_separator(index, delta);
                    self.input.layout_dirty = true;
                    self.note_panes_resized();
                }
                // The separator is chrome: the crosshair hides during the resize drag.
                self.clear_pointer_hover();
                self.refresh_input_cursor();
                return;
            }
            Some(PressMode::Trading { dragging: true }) => {
                self.trading_drag_to(y);
            }
            Some(PressMode::DrawingCreation { capture: true, .. }) => {
                if primary_pressed {
                    self.input.pending_capture = Some((x, y, modifiers));
                }
            }
            Some(PressMode::DrawingCreation { capture: false, .. }) => {
                self.drawing_tool_pointer_move(x, y, modifiers, primary_pressed);
            }
            Some(PressMode::DrawingDrag) if primary_pressed => {
                // The Ctrl/⌘ held to duplicate is the clone gesture, not a magnet override.
                let modifiers = DrawingModifiers {
                    magnet: modifiers.magnet && !self.drawing_duplicate_drag_active(),
                    ..modifiers
                };
                self.drawing_drag_to(x, y, modifiers);
            }
            Some(PressMode::GeneralBrush) if dragging => {
                if let Some(start) = self.input.press.map(|press| press.start) {
                    self.update_input_general_brush(start, (x, y));
                }
            }
            Some(PressMode::DrawingMarquee) if primary_pressed => {
                if self.input.press.is_some_and(|press| press.moved) {
                    self.update_drawing_marquee(x, y);
                }
            }
            Some(PressMode::Pane { price_pan, panning }) if primary_pressed => {
                self.continue_pan(input, update.kind, price_pan, panning);
            }
            #[cfg(feature = "complete")]
            Some(PressMode::NetworkNode {
                series,
                row,
                dragging,
            }) if primary_pressed => {
                if let Some(press) = self.input.press.filter(|press| press.moved) {
                    if !dragging {
                        let (sx, sy) = press.start;
                        self.network_drag(series, row, NetworkDragPhase::Begin(sx, sy));
                        self.set_press_mode(PressMode::NetworkNode {
                            series,
                            row,
                            dragging: true,
                        });
                    }
                    self.network_drag(series, row, NetworkDragPhase::Move(x, y));
                }
            }
            #[cfg(feature = "complete")]
            Some(PressMode::NetworkPan {
                series,
                before,
                panning,
            }) if primary_pressed => {
                if let Some(press) = self.input.press.filter(|press| press.moved) {
                    if !panning {
                        self.set_press_mode(PressMode::NetworkPan {
                            series,
                            before,
                            panning: true,
                        });
                    }
                    self.network_pan(series, before, x - press.start.0, y - press.start.1);
                }
            }
            #[cfg(feature = "complete")]
            Some(PressMode::MapPan {
                owner,
                before,
                panning,
            }) if primary_pressed => {
                if let Some(press) = self.input.press.filter(|press| press.moved) {
                    if !panning {
                        self.set_press_mode(PressMode::MapPan {
                            owner,
                            before,
                            panning: true,
                        });
                    }
                    self.map_pan(owner, before, x - press.start.0, y - press.start.1);
                }
            }
            #[cfg(feature = "complete")]
            Some(PressMode::Orbit3d {
                owner,
                before,
                orbiting,
            }) if primary_pressed => {
                if let Some(press) = self.input.press.filter(|press| press.moved) {
                    if !orbiting {
                        self.set_press_mode(PressMode::Orbit3d {
                            owner,
                            before,
                            orbiting: true,
                        });
                    }
                    self.orbit_rotate(owner, before, x - press.start.0, y - press.start.1);
                }
            }
            None => {
                if self.active_drawing_tool().is_some() {
                    self.drawing_tool_pointer_move(x, y, modifiers, false);
                }
                let hover = self
                    .input
                    .options
                    .panes_resize
                    .then(|| self.pane_separator_at(y, PANE_SEPARATOR_HIT))
                    .flatten();
                if self.separator_hover() != hover {
                    self.set_separator_hover(hover);
                }
            }
            _ => {}
        }
        self.refresh_pointer_hover(x, y, input.timestamp_ms);
        self.refresh_input_cursor();
    }

    /// Primary-button release.
    pub fn input_pointer_up(&mut self, input: PointerInput) {
        self.publishing_time_range(|chart| chart.handle_pointer_up(input));
    }

    fn handle_pointer_up(&mut self, input: PointerInput) {
        self.note_input_device(input.device);
        if input.device == InputDevice::Touch
            && self.input.resolver.state() == GestureState::Pinching
        {
            if !self.input.resolver.contains_pointer(input.id) {
                return;
            }
            let update = self
                .input
                .resolver
                .pointer_up(Self::mouse_sample(input, InputTarget::Pane));
            self.input.frame_dirty = true;
            if update.kind == GestureUpdateKind::RebasedSinglePointer {
                let rebased = PointerInput {
                    id: update.pointer_id,
                    x: update.x,
                    y: update.y,
                    ..input
                };
                let price_pan = self.pane_index_at_y(update.y);
                let price_pan = self
                    .price_pan_target_at(price_pan, update.x, update.y)
                    .map(|target| (price_pan, target));
                self.input.press = Some(Press {
                    id: update.pointer_id,
                    mode: PressMode::Pane {
                        price_pan,
                        panning: false,
                    },
                    touch: true,
                    double_candidate: false,
                    start: (update.x, update.y),
                    moved: true,
                    text_press_selected: None,
                });
                self.input.pointer = Some((rebased.x, rebased.y));
                self.refresh_pointer_hover(rebased.x, rebased.y, input.timestamp_ms);
                self.refresh_input_cursor();
            } else {
                self.input.pointer = None;
                self.clear_pointer_hover();
                self.refresh_input_cursor();
            }
            return;
        }
        if self.input.press.is_some_and(|press| press.id != input.id) {
            return;
        }
        let (x, y) = (input.x, input.y);
        if input.device == InputDevice::Touch {
            self.input.touch_longpress_deadline_ms = None;
        }
        self.input.pointer = Some((x, y));
        self.input.modifiers = input.modifiers;
        self.input.frame_dirty = true;
        if self.delta_tooltip_mouse_up() {
            self.note_delta_tooltip_changed();
        }
        self.input
            .resolver
            .pointer_up(Self::mouse_sample(input, InputTarget::Pane));
        self.clear_trading_pressed();
        self.clear_alert_pressed();
        let profile = HitProfile::for_device(input.device);
        let Some(press) = self.input.press.take() else {
            if input.device == InputDevice::Touch && self.input.touch_tracking.is_none() {
                self.input.pointer = None;
                self.clear_pointer_hover();
            } else {
                self.refresh_pointer_hover(x, y, input.timestamp_ms);
            }
            self.refresh_input_cursor();
            return;
        };
        if press.mode == PressMode::TouchTracking {
            if let Some(mut tracking) = self
                .input
                .touch_tracking
                .filter(|state| state.active_id == Some(input.id))
            {
                self.input.pointer = None;
                if self.input.options.touch_tracking_exit_on_end || tracking.exit_on_release {
                    self.input.touch_tracking = None;
                    self.clear_pointer_hover();
                } else {
                    tracking.active_id = None;
                    self.input.touch_tracking = Some(tracking);
                    self.refresh_pointer_hover(
                        tracking.anchor.0,
                        tracking.anchor.1,
                        input.timestamp_ms,
                    );
                }
                self.refresh_input_cursor();
            }
            return;
        }
        let moved = press.moved
            || (x - press.start.0).abs() + (y - press.start.1).abs() >= CLICK_SLOP_MANHATTAN;
        if press.double_candidate && !moved {
            // The second press opened a gesture session like any press; it closes here without
            // the release action, which the double-click replaces.
            match press.mode {
                PressMode::DrawingDrag => self.finish_drawing_drag(false),
                PressMode::DrawingMarquee => {
                    self.cancel_drawing_marquee();
                }
                PressMode::TimeAxis => self.time_axis_end_scale(),
                PressMode::PriceAxis { pane, target } => {
                    self.price_axis_end_scale(pane, target);
                }
                PressMode::Measure => {
                    self.measure_pointer_up(x, y, drawing_modifiers(input.modifiers));
                }
                PressMode::Trading { dragging: true } => {
                    self.cancel_trading_drag();
                }
                PressMode::Pane { price_pan, panning } => {
                    if let Some((pane, target)) = price_pan {
                        self.price_axis_end_scroll(pane, target);
                    }
                    if panning {
                        self.kinetic_stop();
                        self.time_scale_end_scroll();
                    }
                }
                PressMode::DrawingCreation { capture: true, .. } => self.cancel_drawing_creation(),
                PressMode::DrawingCreation { capture: false, .. }
                | PressMode::Trading { dragging: false }
                | PressMode::Alert
                | PressMode::AlertLine
                | PressMode::Separator { .. }
                | PressMode::TouchTracking
                | PressMode::TouchReticle
                | PressMode::DeltaTooltip
                | PressMode::GeneralBrush
                | PressMode::GeneralLegend { .. }
                | PressMode::TextEditor
                | PressMode::Inert => {}
                // Network gestures begin only past the drag threshold, so an unmoved second
                // press has nothing to undo.
                #[cfg(feature = "complete")]
                PressMode::NetworkNode { .. }
                | PressMode::NetworkPan { .. }
                | PressMode::MapPan { .. }
                | PressMode::Orbit3d { .. } => {}
            }
            self.input.touch_reticle_base = None;
            self.input.last_click = None;
            // A double-tap while a sequence tool is armed finishes it at the reticle, not
            // under the finger.
            let double_input = if press.mode == PressMode::TouchReticle {
                let (rx, ry) = self.touch_reticle_position();
                PointerInput {
                    x: rx,
                    y: ry,
                    ..input
                }
            } else {
                input
            };
            self.input_double_click(
                self.region_at_with_profile(double_input.x, double_input.y, profile),
                double_input,
                press.text_press_selected,
            );
            self.apply_input_magnet();
            if input.device == InputDevice::Touch {
                if self.touch_drawing_reticle() {
                    let (rx, ry) = self.touch_reticle_position();
                    self.input.pointer = Some((rx, ry));
                    self.refresh_pointer_hover(rx, ry, input.timestamp_ms);
                } else {
                    self.input.pointer = None;
                    self.clear_pointer_hover();
                }
            } else {
                self.refresh_pointer_hover(x, y, input.timestamp_ms);
            }
            self.refresh_input_cursor();
            return;
        }
        self.input.last_click = (!moved
            && input.timestamp_ms > 0.0
            && input.timestamp_ms.is_finite())
        .then_some((x, y, input.timestamp_ms));
        let modifiers = drawing_modifiers(input.modifiers);
        let mut created_on_release = false;
        match press.mode {
            PressMode::TextEditor
            | PressMode::Separator { .. }
            | PressMode::Inert
            | PressMode::TouchTracking => {}
            PressMode::DeltaTooltip => {}
            PressMode::GeneralLegend { target } => {
                if !moved
                    && self.general_legend_target_at_for_touch(
                        x,
                        y,
                        input.device == InputDevice::Touch,
                    ) == Some(target)
                {
                    self.toggle_general_legend_target(target);
                    self.push_input_event(ChartInputEvent::Click { x, y });
                }
            }
            PressMode::GeneralBrush => {
                if moved {
                    self.update_input_general_brush(press.start, (x, y));
                    self.push_input_event(ChartInputEvent::GeneralBrushChanged);
                }
                self.input.general_brush_before = None;
            }
            PressMode::TimeAxis => self.time_axis_end_scale(),
            PressMode::PriceAxis { pane, target } => self.price_axis_end_scale(pane, target),
            PressMode::Measure => {
                self.measure_pointer_up(x, y, modifiers);
            }
            PressMode::TouchReticle => {
                self.input.touch_reticle_base = None;
                if !moved {
                    // A tap commits the next anchor at the reticle; a drag only aimed it.
                    let (rx, ry) = self.touch_reticle_position();
                    let update = self.drawing_tool_pointer_down(rx, ry, modifiers);
                    let committed_on_press = update.created.is_some();
                    created_on_release |= committed_on_press;
                    self.note_drawing_created(update.created);
                    let update = self.drawing_tool_pointer_up(rx, ry, modifiers);
                    created_on_release |= update.created.is_some();
                    self.note_drawing_created(update.created);
                    if !committed_on_press && update.created.is_none() {
                        let update = self.drawing_tool_activate(rx, ry, modifiers);
                        created_on_release |= update.created.is_some();
                        self.note_drawing_created(update.created);
                    }
                }
            }
            PressMode::DrawingCreation {
                capture,
                committed_on_press,
            } => {
                if capture {
                    self.flush_coalesced_input();
                }
                let update = self.drawing_tool_pointer_up(x, y, modifiers);
                created_on_release = committed_on_press || update.created.is_some();
                self.note_drawing_created(update.created);
                if !capture && !moved && !committed_on_press && update.created.is_none() {
                    let update = self.drawing_tool_activate(x, y, modifiers);
                    created_on_release |= update.created.is_some();
                    self.note_drawing_created(update.created);
                }
            }
            PressMode::Trading { dragging } => {
                if dragging {
                    self.trading_drag_end();
                }
                if !moved
                    && self
                        .trading_hit_at_with_profile(press.start.0, press.start.1, profile)
                        .zip(self.trading_hit_at_with_profile(x, y, profile))
                        .is_some_and(|(start, end)| {
                            start.object == end.object
                                && start.kind == end.kind
                                && start.annotation_id == end.annotation_id
                        })
                {
                    self.trading_activate_at_with_profile(x, y, profile);
                }
            }
            PressMode::Alert => {
                if !moved && self.alert_create_hit_at_with_profile(x, y, profile) {
                    self.activate_alert_create_at_with_profile(x, y, profile);
                    if input.device == InputDevice::Touch {
                        self.input.touch_tracking = None;
                    }
                }
            }
            PressMode::AlertLine => {
                if !moved
                    && let Some(start) =
                        self.alert_hit_at_with_profile(press.start.0, press.start.1, profile)
                    && let Some(end) = self.alert_hit_at_with_profile(x, y, profile)
                    && start.id == end.id
                {
                    if start.part == AlertHitPart::RemoveButton
                        && end.part == AlertHitPart::RemoveButton
                    {
                        self.remove_alert_by_user(&end.id);
                    } else {
                        self.set_selected_alert(Some(end.id));
                    }
                }
            }
            PressMode::DrawingDrag => {
                self.finish_drawing_drag(moved);
                if !moved {
                    self.input_primary_click(x, y, press.text_press_selected, profile);
                    self.push_input_event(ChartInputEvent::Click { x, y });
                }
            }
            PressMode::DrawingMarquee => {
                if moved {
                    self.update_drawing_marquee(x, y);
                    self.finish_drawing_marquee();
                } else {
                    self.cancel_drawing_marquee();
                    self.input_primary_click(x, y, press.text_press_selected, profile);
                    self.push_input_event(ChartInputEvent::Click { x, y });
                }
            }
            PressMode::Pane { price_pan, panning } => {
                if let Some((pane, target)) = price_pan {
                    self.price_axis_end_scroll(pane, target);
                }
                if panning {
                    self.end_pan(input.timestamp_ms, input.device);
                }
                if !moved && self.replay_selecting() {
                    // The selection click is consumed; a quick next press is a fresh click.
                    self.replay_select_at(x);
                    self.input.last_click = None;
                } else if !moved {
                    self.input_primary_click(x, y, press.text_press_selected, profile);
                    self.push_input_event(ChartInputEvent::Click { x, y });
                }
            }
            #[cfg(feature = "complete")]
            PressMode::NetworkNode {
                series,
                row,
                dragging,
            } => {
                if dragging {
                    self.network_drag(series, row, NetworkDragPhase::End);
                } else if !moved {
                    self.input_primary_click(x, y, press.text_press_selected, profile);
                    self.push_input_event(ChartInputEvent::Click { x, y });
                }
            }
            #[cfg(feature = "complete")]
            PressMode::NetworkPan { .. } | PressMode::MapPan { .. } | PressMode::Orbit3d { .. } => {
                if !moved {
                    self.input_primary_click(x, y, press.text_press_selected, profile);
                    self.push_input_event(ChartInputEvent::Click { x, y });
                }
            }
        }
        self.apply_input_magnet();
        if input.device == InputDevice::Touch {
            self.finish_touch_release_hover(x, y, input.timestamp_ms);
        } else {
            self.refresh_pointer_hover(x, y, input.timestamp_ms);
        }
        if created_on_release {
            // The new drawing appeared under a stationary pointer. Promote it after the next
            // motion, so committing an empty label does not show its hover-only placeholder.
            self.set_hovered_drawing(None);
            self.set_hovered_text(None);
        }
        self.refresh_input_cursor();
    }

    /// The pointer left the chart without a held button. Captured gestures are unaffected; a live
    /// measure stays on screen.
    pub fn input_pointer_leave(&mut self) {
        if self.input.press.is_some() || self.input.touch_tracking.is_some() {
            return;
        }
        if self.touch_drawing_reticle() {
            // The reticle is placement state, not hover: the finger leaving cannot dismiss it.
            self.input.pointer = None;
            self.input.tooltip_deadline_ms = None;
            return;
        }
        self.input.pointer = None;
        self.input.tooltip_deadline_ms = None;
        if self.delta_tooltip_leave() {
            self.note_delta_tooltip_changed();
        }
        self.set_separator_hover(None);
        self.set_crosshair_ohlc_magnet(false);
        self.clear_trading_hover();
        self.clear_pointer_hover();
        self.refresh_input_cursor();
        self.input.frame_dirty = true;
    }

    /// Abandon every in-flight gesture without committing it: capture loss, focus loss, a host
    /// modal occluding the chart, resize, or disposal.
    pub fn input_cancel(&mut self) {
        self.abandon_press();
        self.input.touch_longpress_deadline_ms = None;
        self.input.touch_tracking = None;
        self.stop_input_motion();
        self.input.tooltip_deadline_ms = None;
        self.cancel_measure();
        self.clear_trading_hover();
        self.set_crosshair_ohlc_magnet(false);
        self.set_separator_hover(None);
        self.clear_pointer_hover();
        self.input.pointer = None;
        self.refresh_input_cursor();
        self.input.frame_dirty = true;
    }

    /// Cancel one captured pointer without disturbing a different active pointer.
    pub fn input_cancel_pointer(&mut self, id: u32) {
        if self.input.press.is_some_and(|press| press.id == id)
            || (self.input.resolver.state() == GestureState::Pinching
                && self.input.resolver.contains_pointer(id))
        {
            self.input_cancel();
        }
    }

    /// Modifier keys changed without pointer movement: refresh the drawing magnet live.
    pub fn input_modifiers_changed(&mut self, modifiers: InputModifiers) {
        self.input.modifiers = modifiers;
        if self.apply_input_magnet() {
            self.input.frame_dirty = true;
        }
    }

    /// Secondary click. Cancels any gesture and queues a [`ChartInputEvent::ContextMenu`]. While
    /// a drawing tool is armed the click only disarms it, so no menu opens.
    pub fn input_context_menu(&mut self, x: f64, y: f64) {
        self.commit_drawing_text_edit();
        self.input_cancel();
        if self.active_drawing_tool().is_some() {
            self.cancel_drawing_tool();
            self.refresh_input_cursor();
            return;
        }
        let region = self.region_at(x, y);
        let context = matches!(region, ChartRegion::Pane)
            .then(|| self.chart_context_at(x, y))
            .flatten();
        self.push_input_event(ChartInputEvent::ContextMenu(ChartContextMenu {
            x,
            y,
            region,
            context,
        }));
    }

    // --- wheel ---

    /// One wheel sample in pane coordinates with browser-normalized deltas (`delta / 100`, wheel
    /// up positive). Returns whether the chart consumed it; an unconsumed wheel may scroll the
    /// host page.
    pub fn input_wheel(&mut self, sample: WheelSample) -> bool {
        self.publishing_time_range(|chart| chart.handle_wheel(sample))
    }

    fn handle_wheel(&mut self, sample: WheelSample) -> bool {
        self.note_input_device(InputDevice::Mouse);
        let options = self.input.options;
        let intent = sample.intent(options.wheel_behavior);
        // Auto pans only on the horizontal axis; explicit modes pan along the dominant axis.
        let pan_delta = if options.wheel_behavior != WheelBehavior::Auto
            && sample.delta_x.abs() < sample.delta_y.abs()
        {
            -sample.delta_y
        } else {
            sample.delta_x
        };
        let zoom = matches!(intent, WheelIntent::Zoom | WheelIntent::PanAndZoom)
            && sample.delta_y != 0.0
            && options.wheel_zoom;
        let scroll = matches!(intent, WheelIntent::Pan | WheelIntent::PanAndZoom)
            && pan_delta != 0.0
            && options.wheel_scroll;
        // A bounded Gantt row viewport under the pointer scrolls before any time-scale policy.
        if sample.delta_y != 0.0
            && let Some(pane) = self.pane_at_y(sample.y)
            && self.scroll_general_layout_rows(pane, sample.x, sample.y, sample.delta_y)
        {
            self.stop_input_motion();
            self.input.pointer = Some((sample.x, sample.y));
            self.input.modifiers = sample.modifiers;
            self.input.frame_dirty = true;
            self.refresh_pointer_hover(sample.x, sample.y, sample.timestamp_ms);
            self.refresh_input_cursor();
            return true;
        }
        // A network or map view under the pointer zooms around it, as d3-zoom does: 2^(Δ/5)
        // per normalized notch, so one notch (Δ = 1) is about ±15%.
        #[cfg(feature = "complete")]
        if sample.delta_y != 0.0 && options.wheel_zoom && {
            let factor = (wheel_zoom_scale(sample.delta_y) * 0.2).exp2();
            self.network_zoom_at(sample.x, sample.y, factor)
                || self.map_zoom_at(sample.x, sample.y, factor)
                || self.orbit_zoom_at(sample.x, sample.y, factor)
        } {
            self.stop_input_motion();
            self.input.pointer = Some((sample.x, sample.y));
            self.input.modifiers = sample.modifiers;
            self.input.frame_dirty = true;
            self.refresh_pointer_hover(sample.x, sample.y, sample.timestamp_ms);
            self.refresh_input_cursor();
            return true;
        }
        if !zoom && !scroll {
            return false;
        }
        self.stop_input_motion();
        self.input.pointer = Some((sample.x, sample.y));
        self.input.modifiers = sample.modifiers;
        if zoom {
            let scale = wheel_zoom_scale(sample.delta_y);
            let pane = self.pane_index_at_y(sample.y);
            let price_target = (sample.y <= self.pane_h)
                .then(|| self.price_axis_target_at(pane, sample.x))
                .flatten()
                .filter(|_| {
                    options.wheel_behavior == WheelBehavior::Zoom || options.price_axis_wheel_zoom
                });
            if let Some(target) = price_target {
                self.price_axis_wheel_zoom(pane, target, sample.y, scale);
            } else {
                self.wheel_zoom_time_scale(sample.x, scale, sample.modifiers);
            }
        }
        if scroll {
            self.time_scale_start_scroll(0.0);
            self.time_scale_scroll_to(WHEEL_SCROLL_PX_PER_DELTA * pan_delta);
            self.time_scale_end_scroll();
        }
        self.input.frame_dirty = true;
        self.refresh_pointer_hover(sample.x, sample.y, sample.timestamp_ms);
        self.refresh_input_cursor();
        true
    }

    /// Wheel zoom of the time scale at pane x `x`. Ctrl/Cmd zooms around the pointer; otherwise the
    /// time scale's right-bar policy decides the anchor (by default the right edge stays pinned, as
    /// measured on TradingView). Every host's wheel path resolves the anchor here.
    pub fn wheel_zoom_time_scale(&mut self, x: f64, scale: f64, modifiers: InputModifiers) {
        if modifiers.control || modifiers.meta {
            self.time_scale_zoom_focused(x, scale);
        } else {
            self.time_scale_zoom(x, scale);
        }
    }

    /// A trackpad or touch pinch step (`scale_delta` is the ratio change since the previous step).
    /// Pinching is direct manipulation, so it always zooms around the pinch point regardless of the
    /// wheel's right-edge policy. Returns whether the chart consumed it.
    pub fn input_pinch(&mut self, x: f64, y: f64, scale_delta: f64, timestamp_ms: f64) -> bool {
        self.publishing_time_range(|chart| chart.handle_pinch(x, y, scale_delta, timestamp_ms))
    }

    fn handle_pinch(&mut self, x: f64, y: f64, scale_delta: f64, timestamp_ms: f64) -> bool {
        if !self.input.options.pinch_zoom || !scale_delta.is_finite() || scale_delta == 0.0 {
            return false;
        }
        self.stop_input_motion();
        #[cfg(feature = "complete")]
        let network = self.network_zoom_at(x, y, 1.0 + scale_delta)
            || self.map_zoom_at(x, y, 1.0 + scale_delta)
            || self.orbit_zoom_at(x, y, 1.0 + scale_delta);
        #[cfg(not(feature = "complete"))]
        let network = false;
        if !network {
            self.time_scale_zoom_focused(x, pinch_zoom_scale(scale_delta));
        }
        self.input.frame_dirty = true;
        self.refresh_pointer_hover(x, y, timestamp_ms);
        self.refresh_input_cursor();
        true
    }

    // --- keyboard ---

    /// A key press while the chart has focus. Text editing is routed by the host first because its
    /// key conventions are platform-specific. Only [`CHART_KEY_BINDINGS`] are processed; Escape is
    /// consumed only when it cancelled something. Returns whether the chart consumed the key.
    pub fn input_key_down(
        &mut self,
        key: ChartKey,
        modifiers: InputModifiers,
        repeat: bool,
        now_ms: f64,
    ) -> bool {
        self.publishing_time_range(|chart| chart.handle_key_down(key, modifiers, repeat, now_ms))
    }

    fn handle_key_down(
        &mut self,
        key: ChartKey,
        modifiers: InputModifiers,
        repeat: bool,
        now_ms: f64,
    ) -> bool {
        if !chart_key_bound(key, modifiers) {
            return false;
        }
        if self.replay_active()
            && modifiers
                == (InputModifiers {
                    shift: true,
                    ..InputModifiers::default()
                })
            && matches!(
                key,
                ChartKey::ArrowLeft | ChartKey::ArrowRight | ChartKey::ArrowDown
            )
        {
            // Replay owns Shift+arrows while active, even at either end of the data. A clock the
            // data cannot take leaves replay where it was.
            let changed = match key {
                ChartKey::ArrowRight => self.replay_step_forward(),
                ChartKey::ArrowLeft => self.replay_step_back(),
                _ => self.replay_toggle_play().map(|()| true),
            };
            self.input.frame_dirty |= changed.unwrap_or(false);
            return true;
        }
        let options = self.input.options;
        let step = if modifiers.control || modifiers.shift {
            10.0
        } else {
            1.0
        };
        if !(repeat
            && self
                .input
                .keyboard_nudge
                .as_ref()
                .is_some_and(|nudge| nudge.key == key))
        {
            self.commit_keyboard_nudge();
        }
        let edit_cancelled = if key == ChartKey::Escape {
            self.cancel_drawing_edit_session()
        } else {
            self.commit_drawing_edit_session();
            false
        };
        let arrow = matches!(
            key,
            ChartKey::ArrowLeft | ChartKey::ArrowRight | ChartKey::ArrowUp | ChartKey::ArrowDown
        );
        // Over a 3D plot, or with no pointer and a 3D pane on the chart, arrows orbit its camera,
        // zoom keys dolly it and Home restores the default view.
        #[cfg(feature = "complete")]
        let orbit = if arrow
            || key == ChartKey::Home
            || (options.wheel_zoom && matches!(key, ChartKey::ZoomIn | ChartKey::ZoomOut))
        {
            self.orbit_key_target(self.input.pointer)
        } else {
            None
        };
        let mut panned = false;
        let handled = match key {
            _ if arrow && !modifiers.control && self.keyboard_nudge_drawing().is_some() => {
                self.keyboard_nudge_selected_drawing(key, modifiers.shift)
            }
            #[cfg(feature = "complete")]
            _ if orbit.is_some() => {
                if let Some(owner) = orbit {
                    self.orbit_key(owner, key, modifiers.shift || modifiers.control);
                }
                true
            }
            ChartKey::ArrowUp | ChartKey::ArrowDown | ChartKey::Tab => false,
            ChartKey::ArrowLeft | ChartKey::ArrowRight => {
                panned = true;
                let delta = if key == ChartKey::ArrowLeft {
                    -step
                } else {
                    step
                };
                self.begin_keyboard_pan(key, delta, repeat, now_ms);
                true
            }
            ChartKey::PageUp | ChartKey::PageDown => {
                let page = (self.pane_w / self.bar_spacing() * KEYBOARD_PAGE_FRACTION).max(1.0);
                let direction = if key == ChartKey::PageUp { -1.0 } else { 1.0 };
                self.scroll_to_position(self.scroll_position() + direction * page);
                true
            }
            ChartKey::ZoomIn | ChartKey::ZoomOut if options.wheel_zoom => {
                let step = if key == ChartKey::ZoomIn {
                    KEYBOARD_ZOOM_STEP
                } else {
                    -KEYBOARD_ZOOM_STEP
                };
                self.time_scale_zoom(self.pane_w / 2.0, step);
                true
            }
            ChartKey::ZoomIn | ChartKey::ZoomOut => false,
            ChartKey::Home => {
                self.reset_view();
                self.input.layout_dirty = true;
                true
            }
            ChartKey::End => {
                self.scroll_to_latest();
                true
            }
            ChartKey::Enter => {
                let update = self.drawing_tool_finish();
                self.note_drawing_created(update.created);
                update.created.is_some()
            }
            ChartKey::Backspace
                if self.drawing_tool_sequence_active() && self.drawing_create_active() =>
            {
                self.drawing_tool_pop_anchor()
            }
            ChartKey::Backspace | ChartKey::Delete => self.delete_selection(),
            ChartKey::Escape => {
                // `|=` evaluates every step: one Escape clears all transient state at once.
                let mut cancelled = edit_cancelled;
                cancelled |= self.replay_cancel_selection();
                cancelled |= self.abandon_press();
                cancelled |= self.discard_trading_interaction();
                cancelled |= self.cancel_drawing_tool();
                cancelled |= self.selected_drawing().is_some();
                self.set_selected_drawing(None);
                cancelled |= self.set_selected_alert(None);
                cancelled |= self.clear_volume_profile_selection();
                cancelled |= self.clear_depth_selection();
                cancelled |= self.clear_brushable_ranges();
                if self.general_selected_hit().is_some() {
                    self.clear_general_selection();
                    cancelled = true;
                }
                if self.general_layout_selected_hit().is_some() {
                    self.clear_general_layout_selection();
                    cancelled = true;
                }
                if self.general_brush_state().is_some() {
                    self.clear_general_brush();
                    self.push_input_event(ChartInputEvent::GeneralBrushChanged);
                    cancelled = true;
                }
                // Dismissing a keyboard focus tooltip, like dropping hover, is not consumed.
                self.dismiss_focus_tooltip();
                // Escape always drops hover so crosshair subscribers hear the cursor leave, but
                // hover alone is not consumed: the host's own Escape handling still runs.
                self.clear_pointer_hover();
                self.push_input_event(ChartInputEvent::CrosshairLeft);
                self.input.frame_dirty = true;
                self.refresh_input_cursor();
                cancelled
            }
            ChartKey::Undo => self.undo(),
            ChartKey::Redo => self.redo(),
        };
        if handled {
            if !panned {
                self.stop_kinetic_coast();
            }
            self.input.frame_dirty = true;
            self.refresh_input_cursor();
        }
        handled
    }

    /// Key release. Only a held arrow pan or drawing nudge reacts.
    pub fn input_key_up(&mut self, key: ChartKey) -> bool {
        self.publishing_time_range(|chart| chart.handle_key_up(key))
    }

    fn handle_key_up(&mut self, key: ChartKey) -> bool {
        if self
            .input
            .keyboard_nudge
            .as_ref()
            .is_some_and(|nudge| nudge.key == key)
        {
            self.commit_keyboard_nudge();
            return true;
        }
        if self.input.keyboard_pan.is_none_or(|pan| pan.key != key) {
            return false;
        }
        self.input.keyboard_pan = None;
        self.cancel_keyboard_scroll();
        self.input.frame_dirty = true;
        true
    }

    /// Cancel held-key and gesture motion when a host loses focus or supersedes an old adapter.
    pub fn input_cancel_motion(&mut self) {
        self.stop_input_motion();
    }

    /// A key press while a chart focus target has keyboard focus. Returns whether it was consumed.
    ///
    /// - Price axis: Home restores autoscale; ArrowUp/ArrowDown zoom the range 5% around its
    ///   center.
    /// - Time axis: Home resets the time scale; ArrowLeft/ArrowRight scroll one bar.
    /// - Separator: Home splits the two adjacent panes evenly; ArrowUp/ArrowDown move the divider
    ///   10 px.
    /// - Drawing: the target is selected. Enter opens or commits an edit; while editing, arrows
    ///   nudge 1 px (10 px with Shift), Tab/Shift+Tab cycle the anchor, and Escape restores the
    ///   start. A committed edit is one undo entry. Delete/Backspace remove the drawing.
    pub fn input_target_key_down(
        &mut self,
        target: ChartFocusTarget,
        key: ChartKey,
        modifiers: InputModifiers,
    ) -> bool {
        self.publishing_time_range(|chart| chart.handle_target_key_down(target, key, modifiers))
    }

    fn handle_target_key_down(
        &mut self,
        target: ChartFocusTarget,
        key: ChartKey,
        modifiers: InputModifiers,
    ) -> bool {
        if !matches!(target, ChartFocusTarget::Drawing(_)) {
            self.commit_drawing_edit_session();
        }
        let handled = match target {
            ChartFocusTarget::PriceAxis { pane, target } => match key {
                ChartKey::Home => {
                    let known = self.price_scale_auto_scale_for(pane, target).is_some();
                    if known {
                        self.set_price_scale_auto_scale_for(pane, target, true);
                    }
                    known
                }
                ChartKey::ArrowUp | ChartKey::ArrowDown => {
                    match self.price_scale_visible_range_for(pane, target) {
                        Some((from, to)) => {
                            let center = (from + to) / 2.0;
                            let half = (to - from)
                                * if key == ChartKey::ArrowUp {
                                    PRICE_AXIS_KEY_ZOOM_IN
                                } else {
                                    PRICE_AXIS_KEY_ZOOM_OUT
                                };
                            self.set_price_scale_visible_range_for(
                                pane,
                                target,
                                center - half,
                                center + half,
                            );
                            true
                        }
                        None => false,
                    }
                }
                _ => false,
            },
            ChartFocusTarget::TimeAxis => match key {
                ChartKey::Home => {
                    self.reset_time_scale();
                    true
                }
                ChartKey::ArrowLeft | ChartKey::ArrowRight => {
                    let delta = if key == ChartKey::ArrowLeft {
                        -1.0
                    } else {
                        1.0
                    };
                    self.scroll_to_position(self.scroll_position() + delta);
                    true
                }
                _ => false,
            },
            ChartFocusTarget::Separator(index) if index + 1 < self.panes.len() => {
                let handled = match key {
                    ChartKey::Home => {
                        let share = (self.panes[index].stretch_factor
                            + self.panes[index + 1].stretch_factor)
                            / 2.0;
                        self.panes[index].stretch_factor = share;
                        self.panes[index + 1].stretch_factor = share;
                        true
                    }
                    ChartKey::ArrowUp => {
                        self.drag_pane_separator(index, -SEPARATOR_KEY_STEP);
                        true
                    }
                    ChartKey::ArrowDown => {
                        self.drag_pane_separator(index, SEPARATOR_KEY_STEP);
                        true
                    }
                    _ => false,
                };
                self.input.layout_dirty |= handled;
                if handled {
                    self.note_panes_resized();
                }
                handled
            }
            ChartFocusTarget::Separator(_) => false,
            ChartFocusTarget::Drawing(id) => self.drawing_target_key(id, key, modifiers),
            ChartFocusTarget::GeneralDatum { .. } if key == ChartKey::Escape => {
                self.input_key_down(key, modifiers, false, 0.0)
            }
            ChartFocusTarget::GeneralDatum { series, row }
                if key == ChartKey::Enter
                    && !modifiers.alt
                    && !modifiers.control
                    && !modifiers.meta =>
            {
                if !self.select_general_row(series, row) {
                    return false;
                }
                self.set_selected_drawing(None);
                self.set_selected_series(None);
                self.clear_volume_profile_selection();
                self.clear_depth_selection();
                true
            }
            ChartFocusTarget::GeneralDatum { .. } => false,
            ChartFocusTarget::LayoutDatum { .. } if key == ChartKey::Escape => {
                self.input_key_down(key, modifiers, false, 0.0)
            }
            ChartFocusTarget::LayoutDatum {
                series,
                element,
                row,
            } if key == ChartKey::Enter
                && !modifiers.alt
                && !modifiers.control
                && !modifiers.meta =>
            {
                if !self.select_general_layout_item(series, element, row) {
                    return false;
                }
                #[cfg(feature = "complete")]
                self.toggle_general_layout_node_collapsed(crate::GeneralLayoutHit {
                    series,
                    element,
                    row,
                });
                self.set_selected_drawing(None);
                self.set_selected_series(None);
                self.clear_general_selection();
                self.clear_volume_profile_selection();
                self.clear_depth_selection();
                true
            }
            ChartFocusTarget::LayoutDatum { .. } => false,
        };
        if handled {
            self.stop_input_motion();
            self.input.frame_dirty = true;
            self.refresh_input_cursor();
        }
        handled
    }

    /// The keyboard-focused general datum or layout item, if any.
    pub(crate) fn focus_tooltip_key(&self) -> Option<FocusTooltipKey> {
        self.general_accessibility_focused_hit()
            .map(|hit| FocusTooltipKey::General(hit.series, hit.row))
            .or_else(|| {
                self.general_layout_accessibility_focused_hit()
                    .map(FocusTooltipKey::Layout)
            })
    }

    pub(crate) fn focus_tooltip_dismissed(&self, key: FocusTooltipKey) -> bool {
        self.input.dismissed_focus_tooltip == Some(key)
    }

    /// Forget an Escape dismissal once keyboard focus leaves the chart data.
    pub(crate) fn reset_focus_tooltip_dismissal(&mut self) {
        self.input.dismissed_focus_tooltip = None;
    }

    fn dismiss_focus_tooltip(&mut self) {
        let key = self.focus_tooltip_key();
        if key.is_some() && self.input.dismissed_focus_tooltip != key {
            self.input.dismissed_focus_tooltip = key;
            self.invalidate_frame_overlay();
        }
    }

    // --- internals ---

    fn mouse_sample(input: PointerInput, target: InputTarget) -> PointerSample {
        PointerSample {
            id: input.id,
            device: input.device,
            target,
            modifiers: input.modifiers,
            x: input.x,
            y: input.y,
            timestamp_ms: input.timestamp_ms,
            pressure: 0.5,
            tilt_x: 0.0,
            tilt_y: 0.0,
        }
    }

    pub(crate) fn push_input_event(&mut self, event: ChartInputEvent) {
        if self.input.events.len() == MAX_PENDING_INPUT_EVENTS {
            self.input.events.pop_front();
        }
        self.input.events.push_back(event);
    }

    /// One pending notice covers every history change until the host drains them.
    pub(crate) fn note_history_changed(&mut self) {
        if !self.input.events.contains(&ChartInputEvent::HistoryChanged) {
            self.push_input_event(ChartInputEvent::HistoryChanged);
        }
    }

    /// A separator drag resizes on every motion sample; one pending notice is enough.
    fn note_panes_resized(&mut self) {
        if !self.input.events.contains(&ChartInputEvent::PanesResized) {
            self.push_input_event(ChartInputEvent::PanesResized);
        }
    }

    /// Hover motion can change the comparison on every sample; one pending notice is enough.
    fn note_delta_tooltip_changed(&mut self) {
        self.sync_brushable_areas();
        if !self
            .input
            .events
            .contains(&ChartInputEvent::DeltaTooltipChanged)
        {
            self.push_input_event(ChartInputEvent::DeltaTooltipChanged);
        }
    }

    /// Touch comparisons follow the first two retained touches: one finger previews a point, two
    /// commit a range.
    fn update_touch_delta_tooltip(&mut self) {
        let (xs, count) = self.input.resolver.touch_xs();
        if count > 0 && self.delta_tooltip_touch_move(&xs[..count]) {
            self.note_delta_tooltip_changed();
        }
    }

    fn drawing_target_key(
        &mut self,
        id: DrawingId,
        key: ChartKey,
        modifiers: InputModifiers,
    ) -> bool {
        let Some(drawing) = self
            .drawing(id)
            .filter(|_| !self.drawings_hidden())
            .cloned()
        else {
            self.input.drawing_edit = None;
            return false;
        };
        if self
            .input
            .drawing_edit
            .as_ref()
            .is_some_and(|session| session.before.id != id)
        {
            self.commit_drawing_edit_session();
        }
        if self.selected_drawing() != Some(id) {
            self.set_selected_drawing(Some(id));
        }
        let editing = self.input.drawing_edit.is_some();
        match key {
            ChartKey::Enter if editing => {
                self.commit_drawing_edit_session();
                true
            }
            ChartKey::Enter => {
                self.input.drawing_edit = Some(DrawingEditSession {
                    before: drawing,
                    anchor: None,
                });
                true
            }
            ChartKey::Escape if editing => {
                self.cancel_drawing_edit_session();
                true
            }
            ChartKey::Delete | ChartKey::Backspace => {
                self.commit_drawing_edit_session();
                self.input.last_click = None;
                self.remove_drawing(id)
            }
            ChartKey::Tab if editing => {
                let count = drawing.points.len();
                let Some(session) = self.input.drawing_edit.as_mut().filter(|_| count > 0) else {
                    return false;
                };
                session.anchor = Some(match session.anchor {
                    _ if modifiers.shift && session.anchor.is_none_or(|anchor| anchor == 0) => {
                        count - 1
                    }
                    Some(anchor) if modifiers.shift => anchor - 1,
                    Some(anchor) => (anchor + 1) % count,
                    None => 0,
                });
                true
            }
            ChartKey::ArrowLeft
            | ChartKey::ArrowRight
            | ChartKey::ArrowUp
            | ChartKey::ArrowDown
                if editing =>
            {
                let (dx, dy) = self.drawing_nudge_delta(key, modifiers.shift);
                let anchor = self
                    .input
                    .drawing_edit
                    .as_ref()
                    .and_then(|session| session.anchor);
                self.nudge_selected_drawing_with_history(dx, dy, anchor, false)
            }
            _ => false,
        }
    }

    /// One arrow step for a drawing: horizontal steps are bars (drawings move bar by bar), vertical
    /// steps are px that the nudge widens to at least one price tick. Shift steps ten.
    fn drawing_nudge_delta(&self, key: ChartKey, shift: bool) -> (f64, f64) {
        let step = if shift { 10.0 } else { 1.0 };
        let bar_step = step * self.time_scale.bar_spacing();
        match key {
            ChartKey::ArrowLeft => (-bar_step, 0.0),
            ChartKey::ArrowRight => (bar_step, 0.0),
            ChartKey::ArrowUp => (0.0, -step),
            _ => (0.0, step),
        }
    }

    /// The selected drawing chart-wide arrows move: visible and unlocked.
    fn keyboard_nudge_drawing(&self) -> Option<&Drawing> {
        self.selected_drawing()
            .and_then(|id| self.drawing(id))
            .filter(|drawing| drawing.visible && !drawing.locked)
    }

    /// Move the selected drawing one arrow step, joining a held key's open nudge.
    fn keyboard_nudge_selected_drawing(&mut self, key: ChartKey, shift: bool) -> bool {
        let Some(drawing) = self.keyboard_nudge_drawing() else {
            return false;
        };
        if self.input.keyboard_nudge.is_none() {
            self.input.keyboard_nudge = Some(KeyboardNudge {
                key,
                before: drawing.clone(),
            });
        }
        let (dx, dy) = self.drawing_nudge_delta(key, shift);
        self.nudge_selected_drawing_with_history(dx, dy, None, false);
        // A selected drawing owns the arrows even when a step cannot move it (off-screen anchors),
        // so the chart never pans underneath it.
        true
    }

    /// Close drawing input before the drawing layer hides. A drawing drag, selection box, or
    /// freehand capture is abandoned without committing; held keyboard moves commit as their
    /// usual undo entries; a drawing hover winner is released.
    pub(crate) fn release_drawing_input(&mut self) {
        if matches!(
            self.input.press.map(|press| press.mode),
            Some(
                PressMode::DrawingDrag
                    | PressMode::DrawingMarquee
                    | PressMode::DrawingCreation { .. }
                    | PressMode::TouchReticle
            )
        ) {
            self.abandon_press();
        }
        self.commit_keyboard_nudge();
        self.commit_drawing_edit_session();
        if matches!(self.input.hover, ChartHover::Drawing { .. }) {
            self.input.hover = ChartHover::None;
        }
        self.input.frame_dirty = true;
    }

    /// Record a held arrow nudge as one undo entry.
    fn commit_keyboard_nudge(&mut self) {
        if let Some(nudge) = self.input.keyboard_nudge.take() {
            self.record_drawing_edit(nudge.before);
        }
    }

    /// Record an open keyboard drawing edit as one undo entry.
    fn commit_drawing_edit_session(&mut self) {
        if let Some(session) = self.input.drawing_edit.take() {
            self.record_drawing_edit(session.before);
        }
    }

    /// Discard an open keyboard drawing edit, restoring its start. Returns whether one was open.
    fn cancel_drawing_edit_session(&mut self) -> bool {
        let Some(session) = self.input.drawing_edit.take() else {
            return false;
        };
        self.restore_drawing_points(session.before);
        true
    }

    /// A committed placement. Tools that request typing open the engine session directly.
    fn note_drawing_created(&mut self, created: Option<DrawingId>) {
        let Some(id) = created else {
            return;
        };
        if self.drawing_requests_text_edit(id) {
            self.begin_drawing_text_edit(id, true);
        }
        self.push_input_event(ChartInputEvent::DrawingCreated(id));
    }

    /// Stop every motion owned by an earlier gesture: kinetic coast, held keyboard pan or drawing
    /// nudge (committed), animated scroll, and any stale scroll snapshot.
    fn stop_input_motion(&mut self) {
        self.stop_kinetic_coast();
        self.input.keyboard_pan = None;
        self.commit_keyboard_nudge();
        self.cancel_keyboard_scroll();
        self.cancel_scroll_animation();
    }

    fn stop_kinetic_coast(&mut self) {
        self.kinetic_stop();
        if std::mem::take(&mut self.input.kinetic_active) {
            self.time_scale_end_scroll();
        }
    }

    /// A press that arrives while an earlier one is still open (a lost release) closes the old
    /// gesture without committing it.
    fn end_press_without_commit(&mut self) {
        if self.input.press.is_some() {
            self.input_cancel();
        }
    }

    /// Close the open press without committing it: drags restore their start, captures and
    /// previews are discarded, scale sessions end, and a delta-tooltip gesture settles. Returns
    /// whether a press or pending capture was open.
    fn abandon_press(&mut self) -> bool {
        let open = self.input.press.is_some() || self.input.pending_capture.is_some();
        self.input.resolver.cancel();
        self.abandon_press_state();
        open
    }

    fn abandon_press_state(&mut self) {
        self.input.pending_capture = None;
        self.input.touch_reticle_base = None;
        if let Some(press) = self.input.press.take() {
            match press.mode {
                PressMode::Pane { price_pan, panning } => {
                    if let Some((pane, target)) = price_pan {
                        self.price_axis_end_scroll(pane, target);
                    }
                    if panning {
                        self.kinetic_stop();
                        self.time_scale_end_scroll();
                    }
                }
                PressMode::TimeAxis => self.time_axis_end_scale(),
                PressMode::PriceAxis { pane, target } => self.price_axis_end_scale(pane, target),
                PressMode::Trading { dragging: true } => {
                    self.cancel_trading_drag();
                }
                PressMode::DrawingDrag => self.drawing_drag_cancel(),
                PressMode::DrawingMarquee => {
                    self.cancel_drawing_marquee();
                }
                PressMode::DrawingCreation { capture: true, .. } => self.cancel_drawing_creation(),
                PressMode::GeneralBrush => {
                    if let Some(prior) = self.input.general_brush_before.take()
                        && self.restore_general_brush_state(prior)
                    {
                        self.push_input_event(ChartInputEvent::GeneralBrushChanged);
                    }
                }
                #[cfg(feature = "complete")]
                PressMode::NetworkNode {
                    series,
                    row,
                    dragging: true,
                } => {
                    self.network_drag(series, row, NetworkDragPhase::Cancel);
                }
                #[cfg(feature = "complete")]
                PressMode::NetworkPan {
                    series,
                    before,
                    panning: true,
                } => {
                    self.set_network_view(series, before);
                }
                #[cfg(feature = "complete")]
                PressMode::MapPan {
                    owner,
                    before,
                    panning: true,
                } => {
                    self.set_map_view(owner, before);
                }
                #[cfg(feature = "complete")]
                PressMode::Orbit3d {
                    owner,
                    before,
                    orbiting: true,
                } => {
                    self.set_camera_3d(owner, before);
                }
                _ => {}
            }
        }
        self.clear_trading_pressed();
        if self.delta_tooltip_mouse_up() {
            self.note_delta_tooltip_changed();
        }
    }

    /// The temporary Ctrl/Cmd OHLC magnet applies only to drawing work. Returns whether it changed.
    fn apply_input_magnet(&mut self) -> bool {
        let modifiers = self.input.modifiers;
        let drawing = self.active_drawing_tool().is_some() || self.drawing_drag_active();
        self.set_crosshair_ohlc_magnet((modifiers.control || modifiers.meta) && drawing)
    }

    fn point_on_edited_text(&self, x: f64, y: f64) -> bool {
        let Some(editing) = self.editing_drawing() else {
            return false;
        };
        if self.drawing_text_hit_at(x, y) == Some(editing) {
            return true;
        }
        self.hit_test_drawing(x, y).is_some_and(|hit| {
            hit.id == editing
                && self.drawing(editing).is_some_and(|drawing| {
                    drawing.kind == DrawingKind::Text || drawing.kind.is_text_annotation()
                })
        })
    }

    fn begin_press(&mut self, region: ChartRegion, input: PointerInput) -> PressMode {
        let (x, y) = (input.x, input.y);
        if let Some(target) =
            self.general_legend_target_at_for_touch(x, y, input.device == InputDevice::Touch)
        {
            return PressMode::GeneralLegend { target };
        }
        let options = self.input.options;
        match region {
            ChartRegion::Separator(index) if options.panes_resize => {
                self.set_separator_hover(None);
                self.panes
                    .get(index + 1)
                    .map_or(PressMode::Inert, |below| PressMode::Separator {
                        index,
                        grab_offset_y: y - below.top,
                    })
            }
            ChartRegion::Separator(_) => PressMode::Inert,
            ChartRegion::PriceAxis { pane, target } => {
                if options.axis_scale_price && self.price_axis_scalable(pane, target) {
                    self.price_axis_start_scale(pane, target, y);
                    PressMode::PriceAxis { pane, target }
                } else {
                    PressMode::Inert
                }
            }
            ChartRegion::TimeAxis => {
                if options.axis_scale_time {
                    self.time_axis_start_scale(x);
                    PressMode::TimeAxis
                } else {
                    PressMode::Inert
                }
            }
            ChartRegion::Pane => self.begin_pane_press(input),
        }
    }

    /// The selected, unlocked drawing's anchor handle under a pane point. Handles paint above every
    /// chart object, so they win presses, hover, and the cursor over trading lines too: a
    /// position tool's entry anchor resting on an order line stays draggable.
    fn selected_drawing_anchor_at(&self, x: f64, y: f64) -> Option<DrawingHit> {
        self.selected_drawing_anchor_at_with_profile(x, y, HitProfile::PRECISION)
    }

    fn selected_drawing_anchor_at_with_profile(
        &self,
        x: f64,
        y: f64,
        profile: HitProfile,
    ) -> Option<DrawingHit> {
        self.hit_test_drawing_with_profile(x, y, profile)
            .filter(|hit| {
                matches!(hit.part, DrawingDragPart::Anchor(_))
                    && self.drawing(hit.id).is_some_and(|drawing| !drawing.locked)
            })
    }

    /// Pane-press arbitration, topmost owner first: a live measure, an armed drawing tool, the
    /// selected drawing's anchor handles, trading controls, the crosshair action chip, alert
    /// controls, an existing drawing, the delta tooltip, a Shift measure, then pan. An armed tool
    /// places its anchor anywhere in the pane, including on an order or position line, exactly as
    /// its crosshair cursor promises.
    fn begin_pane_press(&mut self, input: PointerInput) -> PressMode {
        // The trim cursor claims every pane press: a click chooses the replay start bar and a
        // drag still pans to reach it.
        if self.replay_selecting() {
            return self.pane_pan_press(input);
        }
        let (x, y) = (input.x, input.y);
        let profile = HitProfile::for_device(input.device);
        let modifiers = drawing_modifiers(input.modifiers);
        let magnet_only = DrawingModifiers {
            magnet: modifiers.magnet,
            straighten: false,
        };
        if self.measure_active() && self.measure_pointer_down(x, y, false, magnet_only) {
            return PressMode::Measure;
        }
        let tool_armed = self.active_drawing_tool().is_some();
        // Only a trading object a press can act on claims it. A static line, such as a filled
        // position's entry, leaves the press to drawings, Shift measure, and pan.
        if !tool_armed
            && self
                .selected_drawing_anchor_at_with_profile(x, y, profile)
                .is_none()
            && self.trading_cursor_at_with_profile(x, y, profile).is_some()
        {
            self.set_selected_alert(None);
            self.set_trading_pressed_with_profile(x, y, profile);
            let dragging = self.trading_drag_start_at_with_profile(x, y, profile);
            return PressMode::Trading { dragging };
        }
        if !tool_armed && self.alert_create_hit_at_with_profile(x, y, profile) {
            self.set_selected_alert(None);
            return PressMode::Alert;
        }
        if !tool_armed
            && self
                .selected_drawing_anchor_at_with_profile(x, y, profile)
                .is_none()
            && self
                .alert_hit_at_with_profile(x, y, profile)
                .is_some_and(|hit| {
                    matches!(
                        hit.part,
                        AlertHitPart::RemoveButton | AlertHitPart::Pill | AlertHitPart::Badge
                    )
                })
        {
            self.set_alert_pressed_with_profile(x, y, profile);
            return PressMode::AlertLine;
        }
        self.deactivate_trading_group();
        if tool_armed {
            self.set_selected_alert(None);
            let freehand = self
                .active_drawing_tool()
                .is_some_and(|kind| kind.spec().placement.is_freehand());
            if input.device == InputDevice::Touch && !freehand {
                // Touch placement aims a visible reticle instead of committing under the
                // finger: the press remembers the reticle, a drag moves it by the finger's
                // delta, and a release tap commits at it. Freehand keeps direct capture —
                // the stroke itself is its cursor.
                let base = self.touch_reticle_position();
                self.input.touch_reticle_base = Some(base);
                self.set_crosshair_at(base.0, base.1);
                return PressMode::TouchReticle;
            }
            let update = self.drawing_tool_pointer_down(x, y, modifiers);
            self.note_drawing_created(update.created);
            return PressMode::DrawingCreation {
                capture: update.pointer_capture,
                committed_on_press: update.created.is_some(),
            };
        }
        if (input.modifiers.control || input.modifiers.meta)
            && self.drawing_duplicate_drag_start_at(x, y)
        {
            self.set_selected_alert(None);
            return PressMode::DrawingDrag;
        }
        if self.drawing_drag_start_at_with_profile(x, y, profile) {
            self.set_selected_alert(None);
            return PressMode::DrawingDrag;
        }
        if (input.modifiers.control || input.modifiers.meta)
            && input.device != InputDevice::Touch
            && self.hit_test_drawing(x, y).is_none()
            && self.begin_drawing_marquee(x, y)
        {
            return PressMode::DrawingMarquee;
        }
        if self.delta_tooltip_mouse_down_with_shift(x, input.modifiers.shift) {
            self.sync_brushable_areas();
            return PressMode::DeltaTooltip;
        }
        if input.modifiers.shift && self.measure_pointer_down(x, y, true, magnet_only) {
            return PressMode::Measure;
        }
        if self.general_brush_input_active_at(y) {
            self.input.general_brush_before = Some(self.general_brush_state());
            return PressMode::GeneralBrush;
        }
        #[cfg(feature = "complete")]
        if let Some((series, node)) = self.network_press_target(x, y) {
            if let Some(row) = node {
                return PressMode::NetworkNode {
                    series,
                    row,
                    dragging: false,
                };
            }
            if self.input.options.pan_for(input.device)
                && let Some(before) = self.network_view(series)
            {
                return PressMode::NetworkPan {
                    series,
                    before,
                    panning: false,
                };
            }
        }
        #[cfg(feature = "complete")]
        if self.input.options.pan_for(input.device)
            && let Some(owner) = self.orbit_press_target(x, y)
            && let Some(before) = self.camera_3d(owner)
        {
            return PressMode::Orbit3d {
                owner,
                before,
                orbiting: false,
            };
        }
        #[cfg(feature = "complete")]
        if self.input.options.pan_for(input.device)
            && let Some(owner) = self.map_press_target(x, y)
            && let Some(before) = self.map_view(owner)
        {
            return PressMode::MapPan {
                owner,
                before,
                panning: false,
            };
        }
        self.pane_pan_press(input)
    }

    #[cfg(feature = "complete")]
    fn set_press_mode(&mut self, mode: PressMode) {
        if let Some(press) = self.input.press.as_mut() {
            press.mode = mode;
        }
    }

    fn pane_pan_press(&self, input: PointerInput) -> PressMode {
        let (x, y) = (input.x, input.y);
        let price_pan = self
            .input
            .options
            .pan_for(input.device)
            .then(|| {
                let pane = self.pane_index_at_y(y);
                self.price_pan_target_at(pane, x, y)
                    .map(|target| (pane, target))
            })
            .flatten();
        PressMode::Pane {
            price_pan,
            panning: false,
        }
    }

    fn input_double_click(
        &mut self,
        region: ChartRegion,
        input: PointerInput,
        text_press_selected: Option<DrawingId>,
    ) {
        let (x, y) = (input.x, input.y);
        let options = self.input.options;
        match region {
            ChartRegion::TimeAxis if options.axis_double_click_reset_time => {
                self.reset_time_scale();
            }
            ChartRegion::PriceAxis { pane, target } if options.axis_double_click_reset_price => {
                self.reset_price_scale(pane, target);
            }
            ChartRegion::Pane => {
                if self.drawing_tool_sequence_active() {
                    let modifiers = drawing_modifiers(input.modifiers);
                    let update = self.drawing_tool_activate(x, y, modifiers);
                    self.note_drawing_created(update.created);
                    let update = self.drawing_tool_finish();
                    self.note_drawing_created(update.created);
                    return;
                }
                // A double-click on an already-selected text drawing or line opens its editor.
                let selected = self.selected_drawing();
                let editable = selected.is_some() && selected == text_press_selected && {
                    selected
                        .and_then(|id| self.drawing(id))
                        .is_some_and(|drawing| drawing.kind.edits_text_inline())
                };
                if editable {
                    self.input_primary_click(
                        x,
                        y,
                        text_press_selected,
                        HitProfile::for_device(input.device),
                    );
                } else {
                    self.clear_brushable_ranges();
                }
                // Any other double-click on the selected drawing's body asks for its settings.
                if let Some(id) = selected.filter(|&id| {
                    selected == text_press_selected
                        && self.drawing_text_edit().is_none()
                        && self
                            .hit_test_drawing_with_profile(
                                x,
                                y,
                                HitProfile::for_device(input.device),
                            )
                            .is_some_and(|hit| hit.id == id)
                }) {
                    self.push_input_event(ChartInputEvent::DrawingSettingsRequested(id));
                }
                self.push_input_event(ChartInputEvent::DoubleClick { x, y });
            }
            _ => {}
        }
    }

    /// Click-to-select, drawings first: a trend label or drawing hit selects it and clears the
    /// series selection; a miss falls through to the series under the click (or clears it).
    /// Close a drawing drag on release. A duplicate that stayed within the click slop is a
    /// Ctrl-click, not a clone, so it is discarded instead of committing a jittered copy.
    /// A committed duplicate reports `DrawingCreated` like any other new drawing.
    fn finish_drawing_drag(&mut self, moved: bool) {
        let duplicate = self
            .drawing_duplicate_drag_active()
            .then(|| self.drawing_drag.as_ref().map(|drag| drag.id))
            .flatten();
        if !moved && duplicate.is_some() {
            self.drawing_drag_cancel();
            return;
        }
        self.drawing_drag_end();
        if let Some(id) = duplicate.filter(|&id| self.drawing(id).is_some()) {
            self.push_input_event(ChartInputEvent::DrawingCreated(id));
        }
    }

    fn input_primary_click(
        &mut self,
        x: f64,
        y: f64,
        text_press_selected: Option<DrawingId>,
        profile: HitProfile,
    ) {
        if let Some(target) =
            self.general_legend_target_at_for_touch(x, y, profile == HitProfile::TOUCH)
        {
            self.set_selected_alert(None);
            self.toggle_general_legend_target(target);
            return;
        }
        let line_text_hit = self.drawing_text_hit_at(x, y);
        let drawing_hit =
            line_text_hit.is_some() || self.select_drawing_at_with_profile(x, y, profile);
        if let Some(id) = line_text_hit {
            self.set_selected_drawing(Some(id));
        }
        if !drawing_hit && let Some(hit) = self.alert_hit_at_with_profile(x, y, profile) {
            if hit.part == AlertHitPart::RemoveButton {
                self.remove_alert_by_user(&hit.id);
            } else {
                self.set_selected_alert(Some(hit.id));
            }
            return;
        }
        self.set_selected_alert(None);
        // Depth-profile bars paint in pane chrome above volume profiles and series.
        if let Some(id) = (!drawing_hit)
            .then(|| self.depth_profile_at(x, y))
            .flatten()
        {
            self.select_depth_profile(id);
            return;
        }
        if let Some(id) = (!drawing_hit)
            .then(|| self.volume_profile_indicator_at(x, y))
            .flatten()
        {
            self.set_selected_volume_profile_indicator(Some(id));
            return;
        }
        self.clear_volume_profile_selection();
        self.clear_depth_selection();
        // Hover may follow the index axis, but a click selects only the mark under the pointer.
        let general_hit = (!drawing_hit)
            .then(|| self.pane_at_y(y))
            .flatten()
            .and_then(|pane| {
                self.update_general_hover(pane, x, y)?;
                self.general_hit_test(pane, x, y, crate::GeneralHitMode::Exact)
            })
            .is_some_and(|hit| self.select_general_row(hit.series, hit.row));
        if !general_hit {
            self.clear_general_selection();
        }
        let layout_hit = !drawing_hit
            && !general_hit
            && self
                .pane_at_y(y)
                .and_then(|pane| self.update_general_layout_hover(pane, x, y))
                .is_some();
        if layout_hit {
            self.select_general_layout_hovered();
            // A primary click on a tree or dendrogram node with children also folds or unfolds it.
            #[cfg(feature = "complete")]
            if let Some(hit) = self.general_layout_hovered_hit() {
                self.toggle_general_layout_node_collapsed(hit);
            }
        } else {
            self.clear_general_layout_selection();
        }
        let series = (!drawing_hit && !general_hit && !layout_hit)
            .then(|| self.hit_test_series(x, y))
            .flatten();
        self.set_selected_series(series);
        if !drawing_hit {
            return;
        }
        let Some(drawing) = self.selected_drawing().and_then(|id| self.drawing(id)) else {
            return;
        };
        let id = drawing.id;
        let open_editor = if drawing.kind.has_line_text() {
            // An empty line's prompt appears only once the line is selected, so the click that
            // selects it must not also open the editor under the prompt it just revealed.
            line_text_hit == Some(id)
                && (!drawing.text.is_empty() || text_press_selected == Some(id))
        } else {
            (drawing.kind == DrawingKind::Text || drawing.kind.is_text_annotation())
                && (drawing.text.trim().is_empty() || text_press_selected == Some(id))
        };
        if open_editor {
            self.begin_drawing_text_edit(id, true);
            self.push_input_event(ChartInputEvent::TextEditorOpened(id));
        }
    }

    fn continue_pan(
        &mut self,
        input: PointerInput,
        update: GestureUpdateKind,
        price_pan: Option<(usize, PriceScaleTarget)>,
        panning: bool,
    ) {
        let (x, y) = (input.x, input.y);
        match update {
            // Pane panning opens on the threshold sample; movement begins on the next sample.
            GestureUpdateKind::DragStarted
                if !panning && self.input.options.pan_for(input.device) =>
            {
                self.time_scale_start_scroll(x);
                self.kinetic_begin_sampling(
                    self.input.options.kinetic_for(input.device)
                        && !self.input.options.reduced_motion,
                    self.scroll_position(),
                    input.timestamp_ms,
                );
                let price_pan = price_pan.filter(|&(pane, target)| {
                    self.price_scale_auto_scale_for(pane, target) == Some(false)
                });
                if let Some((pane, target)) = price_pan {
                    self.price_axis_start_scroll(pane, target, y);
                }
                if let Some(press) = self.input.press.as_mut() {
                    press.mode = PressMode::Pane {
                        price_pan,
                        panning: true,
                    };
                }
            }
            GestureUpdateKind::DragMoved if panning => {
                self.time_scale_scroll_to(x);
                self.kinetic_add_sample(self.scroll_position(), input.timestamp_ms);
                if let Some((pane, target)) = price_pan {
                    self.price_axis_scroll_to(pane, target, y);
                }
            }
            _ => {}
        }
    }

    /// End a pan: coast when the flick qualifies, otherwise close the scroll session.
    fn end_pan(&mut self, now_ms: f64, device: InputDevice) {
        let coasting = self.input.options.kinetic_for(device)
            && !self.input.options.reduced_motion
            && self.kinetic_release(self.scroll_position(), now_ms);
        if coasting {
            self.input.kinetic_active = true;
        } else {
            self.kinetic_stop();
            self.time_scale_end_scroll();
        }
    }

    fn begin_keyboard_pan(&mut self, key: ChartKey, delta: f64, repeat: bool, now_ms: f64) {
        self.stop_kinetic_coast();
        self.cancel_scroll_animation();
        if self.input.options.reduced_motion {
            self.input.keyboard_pan = None;
            self.cancel_keyboard_scroll();
            self.scroll_to_position(self.scroll_position() + delta);
            return;
        }
        // The engine owns the repeat cadence, so an unchanged OS repeat must not reset velocity;
        // only a new direction or modifier speed retunes the live session.
        let current = self.input.keyboard_pan;
        if !repeat || current != Some(KeyboardPan { key, delta }) {
            self.start_keyboard_scroll(delta, now_ms);
            self.input.keyboard_pan = Some(KeyboardPan { key, delta });
        }
    }

    /// Delete the selection: a drawing or an engine indicator binding is removed here and a removed
    /// binding is reported through [`ChartInputEvent::IndicatorRemoved`]; any other selected
    /// series is host-owned and is requested through [`ChartInputEvent::RemoveSeries`].
    fn delete_selection(&mut self) -> bool {
        if let Some(id) = self.selected_alert().cloned()
            && self.remove_alert_by_user(&id)
        {
            self.input.last_click = None;
            return true;
        }
        if self.remove_selected_drawing() {
            self.input.last_click = None;
            return true;
        }
        if let Some(id) = self.selected_volume_profile_indicator() {
            self.clear_volume_profile_selection();
            if !self.remove_native_primitive(id) {
                return false;
            }
            self.push_input_event(ChartInputEvent::VolumeProfileRemoved(id));
            return true;
        }
        let Some(series) = self.selected_series() else {
            return false;
        };
        if self.external_study_for_series(series).is_none()
            && let Some(binding) = self.indicator_binding_id(series)
            && self.remove_indicator_binding(binding)
        {
            self.set_selected_series(None);
            self.push_input_event(ChartInputEvent::IndicatorRemoved(binding));
            return true;
        }
        self.push_input_event(ChartInputEvent::RemoveSeries(series));
        true
    }

    fn clear_pointer_hover(&mut self) {
        let was_general = self.input.hover == ChartHover::General;
        let published = std::mem::take(&mut self.input.crosshair_published);
        self.clear_crosshair_at();
        self.clear_hover();
        if was_general || published {
            self.queue_sync_event(ChartSyncEventKind::ClearCrosshair);
        }
    }

    /// Hover arbitration, topmost owner first (reference `hitTestPane`): a `Top` host primitive,
    /// a drawing, then series in paint order where a series' own non-bottom primitive blocks it
    /// and every series below; then a `Normal` pane primitive, a general-series item, and finally
    /// a `Bottom` or pane primitive that survives only without a series hit.
    fn arbitrate_hover(
        &mut self,
        x: f64,
        y: f64,
        primitive: Option<HostPrimitiveHit>,
    ) -> ChartHover {
        self.set_hovered_volume_profile(None);
        self.set_hovered_depth_profile(None);
        self.clear_general_layout_hover();
        let Some(pane) = self.pane_at_y(y) else {
            self.set_hovered_series(None);
            self.set_hovered_text(None);
            self.set_hovered_drawing(None);
            self.clear_general_hover();
            return ChartHover::None;
        };
        let general = self.update_general_hover(pane, x, y).is_some();
        if let Some(hit) = primitive.filter(|hit| hit.layer == HostPrimitiveLayer::Top) {
            self.clear_general_hover();
            self.set_hovered_series(hit.series);
            self.set_hovered_text(None);
            self.set_hovered_drawing(None);
            return ChartHover::HostPrimitive(hit);
        }
        if let Some((id, cursor)) = self.update_drawing_hover(x, y) {
            self.clear_general_hover();
            self.set_hovered_series(None);
            return ChartHover::Drawing { id, cursor };
        }
        if let Some(id) = self.depth_profile_at(x, y) {
            self.clear_general_hover();
            self.set_hovered_series(None);
            self.set_hovered_depth_profile(Some(id));
            return ChartHover::DepthProfile(id);
        }
        // Profile bars paint over their source series, so they win against series below them.
        if let Some(id) = self.volume_profile_indicator_at(x, y) {
            self.clear_general_hover();
            self.set_hovered_series(None);
            self.set_hovered_volume_profile(Some(id));
            return ChartHover::VolumeProfile(id);
        }
        let mut best: Option<SeriesHit> = None;
        for index in (0..self.series_order.len()).rev() {
            let id = self.series_order[index];
            if let Some(hit) = primitive
                .filter(|hit| hit.series == Some(id) && hit.layer != HostPrimitiveLayer::Bottom)
            {
                self.clear_general_hover();
                return match best {
                    Some(best) => {
                        self.set_hovered_series(Some(best.series));
                        ChartHover::Series(best.series)
                    }
                    None => {
                        self.set_hovered_series(hit.series);
                        ChartHover::HostPrimitive(hit)
                    }
                };
            }
            if self
                .series_entry(id)
                .is_none_or(|series| series.pane_index != pane)
            {
                continue;
            }
            let Some(candidate) = self.hit_test_one_series(id, x, y) else {
                continue;
            };
            if best.is_none_or(|current| candidate.is_better_than(&current)) {
                best = Some(candidate);
            }
        }
        if let Some(hit) = best {
            self.clear_general_hover();
            self.set_hovered_series(Some(hit.series));
            return ChartHover::Series(hit.series);
        }
        if let Some(hit) =
            primitive.filter(|hit| hit.layer == HostPrimitiveLayer::Normal && hit.series.is_none())
        {
            self.clear_general_hover();
            self.set_hovered_series(None);
            return ChartHover::HostPrimitive(hit);
        }
        if general {
            self.set_hovered_series(None);
            return ChartHover::General;
        }
        if self.update_general_layout_hover(pane, x, y).is_some() {
            self.set_hovered_series(None);
            return ChartHover::Layout;
        }
        if let Some(hit) = primitive {
            self.set_hovered_series(hit.series);
            return ChartHover::HostPrimitive(hit);
        }
        self.set_hovered_series(None);
        ChartHover::None
    }

    /// Crosshair and hover promotion for a pointer position. Over axis strips or a separator the
    /// crosshair hides, and it stays hidden for a whole axis or separator drag wherever the
    /// pointer travels; during any other captured drag it keeps tracking, clamped into the plot.
    fn refresh_pointer_hover(&mut self, x: f64, y: f64, now_ms: f64) {
        let captured = self.input.press.is_some();
        if matches!(
            self.input.press.map(|press| press.mode),
            Some(PressMode::Separator { .. } | PressMode::TimeAxis | PressMode::PriceAxis { .. })
        ) {
            self.clear_pointer_hover();
            return;
        }
        // A finger has no hover. Tapping, panning, or the finger left after a pinch on a
        // financial pane shows no crosshair; inspection starts only from a long press. The replay
        // trim cursor is the selection feedback, so it still follows the finger.
        if let Some(press) = self.input.press
            && press.touch
            && matches!(press.mode, PressMode::Pane { .. })
            && !self.replay_selecting()
            && self
                .pane_at_y(press.start.1)
                .is_some_and(|pane| self.pane_uses_financial_time(pane))
        {
            self.clear_pointer_hover();
            return;
        }
        let outside_plot = x < 0.0 || x > self.pane_w || y < 0.0 || y > self.pane_h;
        if !captured && (outside_plot || !matches!(self.region_at(x, y), ChartRegion::Pane)) {
            self.clear_pointer_hover();
            return;
        }
        let x = x.clamp(0.0, self.pane_w.max(0.0));
        let y = y.clamp(0.0, self.pane_h.max(0.0));
        let previous_general = self.general_hovered_key();
        let was_general = self.input.hover == ChartHover::General;
        self.set_crosshair_at(x, y);
        // The trim cursor addresses bars only, so no chart object takes hover feedback.
        if self.replay_selecting() {
            self.clear_hover();
            if self.clear_trading_hover() {
                self.input.tooltip_deadline_ms = None;
            }
            if was_general {
                self.queue_sync_event(ChartSyncEventKind::ClearCrosshair);
            }
            return;
        }
        // Host primitives are re-arbitrated by hosts that own them through
        // `resolve_pointer_hover`; the built-in candidates resolve here.
        self.input.host_primitive_cursor = false;
        self.input.hover = self.arbitrate_hover(x, y, None);
        if self.input.hover == ChartHover::General {
            let current_general = self.general_hovered_key();
            if (!was_general || previous_general != current_general)
                && let Some(pane) = self.pane_at_y(y)
                && let Some(position) = self.general_crosshair_sync_at(pane)
            {
                self.queue_sync_event(ChartSyncEventKind::GeneralCrosshair { position });
            }
        } else {
            if was_general {
                self.queue_sync_event(ChartSyncEventKind::ClearCrosshair);
            }
            self.publish_pointer_crosshair();
            self.input.crosshair_published = true;
        }
        // A live measure or an armed tool claims every press, so trading objects show no hover
        // feedback that would promise a drag or click they will not receive. Otherwise only a
        // changed trading hover restarts the dwell; holding still lets it elapse.
        if self.measure_active()
            || self.active_drawing_tool().is_some()
            || (!captured && self.selected_drawing_anchor_at(x, y).is_some())
        {
            if self.clear_trading_hover() {
                self.input.tooltip_deadline_ms = None;
            }
            self.clear_alert_hover();
        } else if !captured {
            if self.set_trading_hover(x, y) {
                let on_close = self
                    .trading_hit_at(x, y)
                    .is_some_and(|hit| hit.kind == TradingHitKind::CancelButton);
                self.input.tooltip_deadline_ms =
                    on_close.then_some(now_ms + TRADING_TOOLTIP_DWELL_MS);
            }
            if self.trading_hit_at(x, y).is_some() {
                self.clear_alert_hover();
            } else {
                self.set_alert_hover(x, y);
            }
        }
    }

    pub(crate) fn refresh_input_cursor(&mut self) {
        self.input.cursor = self.resolve_input_cursor();
    }

    fn resolve_input_cursor(&self) -> ChartCursor {
        let Some((x, y)) = self.input.pointer else {
            return if self.pane_horizontal_domain(0) == Some(HorizontalDomain::FinancialTime) {
                ChartCursor::Crosshair
            } else {
                ChartCursor::Default
            };
        };
        let options = self.input.options;
        if let Some(press) = self.input.press {
            match press.mode {
                PressMode::Pane { panning: true, .. } | PressMode::DrawingDrag => {
                    return ChartCursor::Grabbing;
                }
                PressMode::TimeAxis => return ChartCursor::ResizeHorizontal,
                PressMode::PriceAxis { .. } => return ChartCursor::ResizeVertical,
                PressMode::Separator { .. } => return ChartCursor::ResizeRow,
                PressMode::Trading { dragging: true } => return ChartCursor::VerticalGrabbing,
                PressMode::Trading { dragging: false }
                | PressMode::Alert
                | PressMode::AlertLine
                | PressMode::GeneralLegend { .. } => {
                    return ChartCursor::Pointer;
                }
                PressMode::TextEditor => return ChartCursor::Text,
                PressMode::Measure
                | PressMode::DrawingCreation { .. }
                | PressMode::DrawingMarquee
                | PressMode::TouchTracking
                | PressMode::TouchReticle
                | PressMode::DeltaTooltip
                | PressMode::GeneralBrush => {
                    return ChartCursor::Crosshair;
                }
                PressMode::Pane { panning: false, .. } | PressMode::Inert => {}
                #[cfg(feature = "complete")]
                PressMode::NetworkNode { .. }
                | PressMode::NetworkPan { panning: true, .. }
                | PressMode::MapPan { panning: true, .. }
                | PressMode::Orbit3d { orbiting: true, .. } => {
                    return ChartCursor::Grabbing;
                }
                #[cfg(feature = "complete")]
                PressMode::NetworkPan { panning: false, .. }
                | PressMode::MapPan { panning: false, .. }
                | PressMode::Orbit3d {
                    orbiting: false, ..
                } => {}
            }
        }
        match self.region_at(x, y) {
            ChartRegion::Separator(_) if options.panes_resize => return ChartCursor::ResizeRow,
            ChartRegion::Separator(_) | ChartRegion::Pane => {}
            ChartRegion::PriceAxis { pane, target } => {
                return if options.axis_scale_price && self.price_axis_scalable(pane, target) {
                    ChartCursor::ResizeVertical
                } else {
                    ChartCursor::Default
                };
            }
            ChartRegion::TimeAxis => {
                return if options.axis_scale_time {
                    ChartCursor::ResizeHorizontal
                } else {
                    ChartCursor::Default
                };
            }
        }
        if self.replay_selecting()
            && self
                .pane_at_y(y)
                .is_some_and(|pane| self.pane_uses_financial_time(pane))
        {
            return ChartCursor::Trim;
        }
        // A live measure or an armed tool keeps the crosshair over every chart object.
        if self.measure_active() || self.active_drawing_tool().is_some() {
            return ChartCursor::Crosshair;
        }
        if self.trading_preview().is_some() {
            return ChartCursor::VerticalGrabbing;
        }
        if let Some(hit) = self.selected_drawing_anchor_at(x, y) {
            return ChartCursor::from_hit_name(hit.cursor);
        }
        if let Some(cursor) = self.trading_cursor_at(x, y) {
            return match cursor {
                TradingCursor::Grab => ChartCursor::VerticalGrab,
                TradingCursor::Pointer => ChartCursor::Pointer,
            };
        }
        if self.alert_create_hit_at(x, y) {
            return ChartCursor::Pointer;
        }
        if self
            .alert_hit_at(x, y)
            .is_some_and(|hit| matches!(hit.part, AlertHitPart::RemoveButton | AlertHitPart::Badge))
        {
            return ChartCursor::Pointer;
        }
        if self.input.host_primitive_cursor {
            return ChartCursor::HostPrimitive;
        }
        if let Some((_, name)) = self.drawing_hover_at(x, y) {
            return ChartCursor::from_hit_name(name);
        }
        if self.general_brush_input_active_at(y) {
            return ChartCursor::Crosshair;
        }
        #[cfg(feature = "complete")]
        if self
            .network_press_target(x, y)
            .is_some_and(|(_, node)| node.is_some())
        {
            return ChartCursor::Move;
        }
        if self.hovered_series().is_some()
            || self.hovered_volume_profile_indicator().is_some()
            || self.hovered_depth_profile().is_some()
            || self.general_layout_hovered_hit().is_some()
            || self.general_legend_target_at(x, y).is_some()
        {
            return ChartCursor::Pointer;
        }
        if self
            .pane_at_y(y)
            .and_then(|pane| self.pane_horizontal_domain(pane))
            == Some(HorizontalDomain::FinancialTime)
        {
            ChartCursor::Crosshair
        } else {
            ChartCursor::Default
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aeris_charts_render::draw_list::Prim;

    const BARS: usize = 60;

    fn chart() -> ChartEngine {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let times: Vec<f64> = (0..BARS).map(|i| 1_000.0 + i as f64 * 60.0).collect();
        let open: Vec<f64> = (0..BARS).map(|i| 100.0 + (i % 7) as f64).collect();
        let high: Vec<f64> = open.iter().map(|value| value + 3.0).collect();
        let low: Vec<f64> = open.iter().map(|value| value - 3.0).collect();
        let close: Vec<f64> = open.iter().map(|value| value + 1.0).collect();
        chart
            .set_series_data(0, &times, &open, &high, &low, &close)
            .unwrap();
        relayout(&mut chart);
        chart.fit_content();
        chart.autoscale_visible();
        chart
    }

    fn relayout(chart: &mut ChartEngine) {
        chart.recompute_layout_with_measure(true, |_, _| 48.0, |_, _| 48.0);
    }

    fn at(x: f64, y: f64) -> PointerInput {
        PointerInput {
            x,
            y,
            ..PointerInput::default()
        }
    }

    fn general_brush_chart() -> ChartEngine {
        let mut chart = ChartEngine::new_with_initial_domain(
            640.0,
            400.0,
            1.0,
            HorizontalDomain::Category {
                scale: CategoryScaleType::Band,
            },
        )
        .unwrap();
        chart
            .add_general_axis(GeneralAxisOptions::new(
                "x",
                0,
                AxisDimension::X,
                GeneralScaleType::Band,
            ))
            .unwrap();
        chart
            .add_general_axis(GeneralAxisOptions::new(
                "y",
                0,
                AxisDimension::Y,
                GeneralScaleType::Linear,
            ))
            .unwrap();
        let dataset = chart
            .create_general_xy_dataset(GeneralXyInput::Category {
                ids: None,
                categories: vec!["A".into(), "B".into(), "C".into(), "D".into()],
                category_indices: vec![0, 1, 2, 3],
                y: vec![1.0, 2.0, 3.0, 4.0],
                y_valid: None,
            })
            .unwrap();
        chart
            .add_general_series(GeneralSeriesOptions::column(0, dataset, "x", "y"))
            .unwrap();
        relayout(&mut chart);
        chart
    }

    fn sync_kinds(chart: &mut ChartEngine) -> Vec<ChartSyncEventKind> {
        chart
            .take_sync_events()
            .into_iter()
            .map(|event| event.kind)
            .collect()
    }

    fn line_counts(chart: &mut ChartEngine) -> (usize, usize) {
        let frame = chart.build_frame();
        let main = &frame.panes[0].main;
        (
            main.iter()
                .filter(|primitive| matches!(primitive, Prim::VLine { .. }))
                .count(),
            main.iter()
                .filter(|primitive| matches!(primitive, Prim::HLine { .. }))
                .count(),
        )
    }

    #[test]
    fn hovering_publishes_the_crosshair_once_per_delivery_and_leaving_clears_it() {
        let mut chart = chart();
        assert!(sync_kinds(&mut chart).is_empty());
        chart.input_pointer_move(at(300.0, 200.0), false);
        chart.input_pointer_move(at(320.0, 210.0), false);
        let kinds = sync_kinds(&mut chart);
        assert_eq!(kinds.len(), 1, "undelivered crosshair samples coalesce");
        let ChartSyncEventKind::Crosshair { position } = &kinds[0] else {
            panic!("expected a crosshair, got {kinds:?}");
        };
        assert_eq!(Some(position.time), chart.coordinate_to_time(320.0));
        chart.input_pointer_leave();
        assert_eq!(
            sync_kinds(&mut chart),
            vec![ChartSyncEventKind::ClearCrosshair]
        );
    }

    #[test]
    fn panning_and_wheel_zoom_publish_the_visible_time_range_but_host_ranges_do_not() {
        let mut chart = chart();
        chart.set_visible_logical_range(10.0, 40.0);
        assert!(sync_kinds(&mut chart).is_empty());
        let (x, y) = empty_pane_point(&chart);
        chart.input_pointer_down(at(x, y), 1);
        chart.input_pointer_move(at(x - 30.0, y), true);
        chart.input_pointer_move(at(x - 60.0, y), true);
        chart.input_pointer_up(at(x - 60.0, y));
        let (from, to) = chart.visible_time_range().unwrap();
        let kinds = sync_kinds(&mut chart);
        assert!(
            kinds.contains(&ChartSyncEventKind::VisibleTimeRange {
                range: VisibleTimeRangeSync { from, to }
            }),
            "{kinds:?}"
        );
        assert!(chart.input_wheel(WheelSample {
            x: 400.0,
            y: 200.0,
            delta_y: 1.0,
            ..WheelSample::default()
        }));
        assert!(
            sync_kinds(&mut chart)
                .iter()
                .any(|kind| matches!(kind, ChartSyncEventKind::VisibleTimeRange { .. }))
        );
    }

    #[test]
    fn a_linked_crosshair_shares_its_price_only_with_the_same_price_series() {
        let mut source = chart();
        source.set_sync_price_key(Some("A".into()));
        source.input_pointer_move(at(300.0, 200.0), false);
        let kinds = sync_kinds(&mut source);

        let mut same = chart();
        same.set_sync_price_key(Some("A".into()));
        let (vertical, horizontal) = line_counts(&mut same);
        assert!(same.apply_external_sync_event(&kinds[0]));
        assert_eq!(line_counts(&mut same), (vertical + 1, horizontal + 1));

        let mut other = chart();
        other.set_sync_price_key(Some("B".into()));
        assert!(other.apply_external_sync_event(&kinds[0]));
        assert_eq!(
            line_counts(&mut other),
            (vertical + 1, horizontal),
            "another symbol shows the time line alone"
        );
        assert!(
            sync_kinds(&mut other).is_empty(),
            "applied events never echo"
        );
    }

    #[test]
    fn a_linked_time_marks_the_bar_that_holds_it() {
        let mut chart = chart();
        let position = |time| CrosshairSyncPosition {
            time,
            price: 100.0,
            pane_index: 0,
            price_key: None,
        };
        assert!(chart.apply_external_crosshair(Some(position(1_000.0 + 5.0 * 60.0 + 30.0))));
        let x = chart.crosshair.unwrap().0;
        assert!((x - chart.time_scale.index_to_coordinate(5)).abs() < 1e-9);
        assert!(chart.apply_external_crosshair(Some(position(10.0))));
        assert_eq!(
            chart.crosshair, None,
            "a time before the history has no bar"
        );
    }

    #[test]
    fn general_plot_hover_uses_default_cursor_without_losing_hover_position() {
        let mut chart =
            ChartEngine::new_with_initial_domain(640.0, 400.0, 1.0, HorizontalDomain::Layout)
                .unwrap();
        relayout(&mut chart);
        chart.input_pointer_move(at(120.0, 100.0), false);
        assert_eq!(chart.crosshair, Some((120.0, 100.0)));
        assert_eq!(chart.input_cursor(), ChartCursor::Default);
        assert!(
            !chart.build_frame().panes[0]
                .main
                .iter()
                .any(|primitive| { matches!(primitive, Prim::VLine { .. } | Prim::HLine { .. }) })
        );
        chart.input_pointer_leave();
        assert_eq!(chart.input_cursor(), ChartCursor::Default);
    }

    #[test]
    fn general_brush_drag_uses_engine_input_for_mouse_touch_and_capture_cancel() {
        let mut chart = general_brush_chart();
        let plot = chart.general_plot_rect(0).unwrap();
        let y = plot.y + plot.height / 2.0;
        let from = plot.width * 0.2;
        let to = plot.width * 0.8;
        chart.set_general_brush_input_axis(Some("x")).unwrap();
        let scroll = chart.scroll_position();
        chart.input_pointer_down(at(from, y), 1);
        chart.input_pointer_move(at(to, y), true);
        chart.input_pointer_up(at(to, y));
        let prior = chart.general_brush_snapshot().unwrap();
        assert!(matches!(prior.range, GeneralBrushRange::Category(_)));
        assert!(prior.items.len() >= 2);
        assert_eq!(chart.scroll_position(), scroll, "a brush drag cannot pan");

        let touch = |x| PointerInput {
            id: 7,
            device: InputDevice::Touch,
            x,
            y,
            ..PointerInput::default()
        };
        chart.input_pointer_down(touch(plot.width * 0.5), 1);
        assert!(!chart.input_touch_page_scroll_candidate(7));
        chart.input_pointer_move(touch(plot.width * 0.95), true);
        assert_ne!(chart.general_brush_snapshot(), Some(prior.clone()));
        chart.input_cancel_pointer(7);
        assert_eq!(chart.general_brush_snapshot(), Some(prior));

        let full = chart.select_full_general_brush("x").unwrap();
        assert_eq!(
            full.range,
            GeneralBrushRange::Category(["A".into(), "D".into()])
        );
        let moved = chart
            .nudge_general_brush(GeneralBrushEndpoint::Start, 1)
            .unwrap();
        assert_eq!(
            moved.range,
            GeneralBrushRange::Category(["B".into(), "D".into()])
        );
        assert!(
            chart
                .nudge_general_brush(GeneralBrushEndpoint::End, 0)
                .is_err()
        );
        assert_eq!(chart.general_brush_snapshot(), Some(moved));
        chart.take_input_events();
        assert!(chart.input_key_down(ChartKey::Escape, InputModifiers::default(), false, 0.0,));
        assert!(chart.general_brush_snapshot().is_none());
        assert!(
            chart
                .take_input_events()
                .iter()
                .any(|event| matches!(event, ChartInputEvent::GeneralBrushChanged))
        );
    }

    #[test]
    fn general_vertical_brush_uses_chart_y_coordinates() {
        let mut chart = general_brush_chart();
        let plot = chart.general_plot_rect(0).unwrap();
        let x = plot.width * 0.5;
        let from = plot.y + plot.height * 0.2;
        let to = plot.y + plot.height * 0.8;
        chart.set_general_brush_input_axis(Some("y")).unwrap();
        chart.input_pointer_down(at(x, from), 1);
        chart.input_pointer_move(at(x, to), true);
        chart.input_pointer_up(at(x, to));
        let snapshot = chart.general_brush_snapshot().unwrap();
        assert_eq!(snapshot.dimension, AxisDimension::Y);
        assert!(matches!(snapshot.range, GeneralBrushRange::Numeric([low, high]) if low < high));
        assert!(!snapshot.items.is_empty());
    }

    #[test]
    fn focused_general_row_selects_by_identity_and_escape_clears_it() {
        let mut chart = general_brush_chart();
        let series = chart.general_series_order(Some(0))[0];
        let target = ChartFocusTarget::GeneralDatum { series, row: 2 };
        assert!(chart.input_target_key_down(target, ChartKey::Enter, InputModifiers::default(),));
        assert_eq!(chart.general_selected_hit().unwrap().row, 2);
        assert!(!chart.input_target_key_down(
            ChartFocusTarget::GeneralDatum { series, row: 99 },
            ChartKey::Enter,
            InputModifiers::default(),
        ));
        assert_eq!(chart.general_selected_hit().unwrap().row, 2);
        assert!(chart.input_key_down(ChartKey::Escape, InputModifiers::default(), false, 0.0,));
        assert!(chart.general_selected_hit().is_none());
    }

    #[test]
    fn focused_polar_rows_select_by_identity_and_escape_clears_them() {
        for kind in [
            GeneralSeriesKind::Pie,
            GeneralSeriesKind::Radar,
            GeneralSeriesKind::PolarArea,
            GeneralSeriesKind::RadialBar,
        ] {
            let mut chart =
                ChartEngine::new_with_initial_domain(640.0, 400.0, 1.0, HorizontalDomain::Polar)
                    .unwrap();
            chart
                .add_general_axis(GeneralAxisOptions::new(
                    "angle",
                    0,
                    AxisDimension::Angle,
                    GeneralScaleType::AngularCategory,
                ))
                .unwrap();
            chart
                .add_general_axis(GeneralAxisOptions::new(
                    "radius",
                    0,
                    AxisDimension::Radius,
                    GeneralScaleType::RadialLinear,
                ))
                .unwrap();
            let dataset = chart
                .create_general_xy_dataset(GeneralXyInput::Category {
                    ids: Some(vec![
                        crate::GeneralRowId::Text("north".into()),
                        crate::GeneralRowId::Text("south".into()),
                        crate::GeneralRowId::Text("west".into()),
                    ]),
                    categories: vec!["North".into(), "South".into(), "West".into()],
                    category_indices: vec![0, 1, 2],
                    y: vec![2.0, 3.0, 5.0],
                    y_valid: None,
                })
                .unwrap();
            let options = match kind {
                GeneralSeriesKind::Pie => GeneralSeriesOptions::pie(0, dataset, "angle", "radius"),
                GeneralSeriesKind::Radar => {
                    GeneralSeriesOptions::radar(0, dataset, "angle", "radius")
                }
                GeneralSeriesKind::PolarArea => {
                    GeneralSeriesOptions::polar_area(0, dataset, "angle", "radius")
                }
                GeneralSeriesKind::RadialBar => {
                    GeneralSeriesOptions::radial_bar(0, dataset, "angle", "radius")
                }
                _ => unreachable!(),
            };
            let series = chart.add_general_series(options).unwrap();
            relayout(&mut chart);
            let snapshot = chart.general_accessibility_snapshot(series, 0, 3).unwrap();
            assert_eq!(snapshot.items[1].x_label, "South");
            assert_eq!(snapshot.items[1].value, Some(3.0));
            let target = ChartFocusTarget::GeneralDatum { series, row: 1 };
            assert!(chart.input_target_key_down(
                target,
                ChartKey::Enter,
                InputModifiers::default()
            ));
            let selected = chart.general_selected_hit().unwrap();
            assert_eq!(selected.row, 1);
            assert_eq!(
                selected.row_id,
                crate::GeneralRowIdentity::Explicit(crate::GeneralRowId::Text("south".into()))
            );
            assert!(chart.input_key_down(ChartKey::Escape, InputModifiers::default(), false, 0.0));
            assert!(chart.general_selected_hit().is_none());
            let plot = chart.general_plot_rect(0).unwrap();
            let pointer = (1..100)
                .flat_map(|y| (1..100).map(move |x| (x, y)))
                .map(|(x, y)| {
                    (
                        plot.width * x as f64 / 100.0,
                        plot.y + plot.height * y as f64 / 100.0,
                    )
                })
                .find(|&(x, y)| {
                    chart
                        .general_hit_test(0, x, y, crate::GeneralHitMode::Exact)
                        .is_some_and(|hit| hit.series == series && hit.row == 1)
                })
                .expect("every positive polar row has a hittable region");
            click(&mut chart, pointer.0, pointer.1);
            assert_eq!(chart.general_selected_hit().unwrap().row, 1, "{kind:?}");
        }
    }

    fn shifted(x: f64, y: f64) -> PointerInput {
        PointerInput {
            modifiers: InputModifiers {
                shift: true,
                ..InputModifiers::default()
            },
            ..at(x, y)
        }
    }

    fn click(chart: &mut ChartEngine, x: f64, y: f64) {
        chart.input_pointer_down(at(x, y), 1);
        chart.input_pointer_up(at(x, y));
    }

    fn drag(chart: &mut ChartEngine, from: (f64, f64), to: (f64, f64)) {
        chart.input_pointer_down(at(from.0, from.1), 1);
        for step in 1..=4 {
            let t = f64::from(step) / 4.0;
            let x = from.0 + (to.0 - from.0) * t;
            let y = from.1 + (to.1 - from.1) * t;
            chart.input_pointer_move(at(x, y), true);
        }
        chart.input_pointer_up(at(to.0, to.1));
    }

    fn empty_pane_point(chart: &ChartEngine) -> (f64, f64) {
        (40..chart.pane_w as i32)
            .step_by(17)
            .flat_map(|x| (20..chart.pane_h as i32).step_by(13).map(move |y| (x, y)))
            .map(|(x, y)| (f64::from(x), f64::from(y)))
            .find(|&(x, y)| {
                chart.hit_test_series(x, y).is_none() && chart.region_at(x, y) == ChartRegion::Pane
            })
            .expect("the pane has empty space")
    }

    fn series_point(chart: &ChartEngine) -> (f64, f64) {
        let x = chart.time_scale.index_to_coordinate(30);
        let y = chart.series_price_to_coordinate(0, 101.0).unwrap();
        assert_eq!(chart.hit_test_series(x, y), Some(0));
        (x, y)
    }

    fn volume_profile_chart() -> (ChartEngine, SeriesId, crate::NativePrimitiveId) {
        let mut chart = chart();
        let volume = chart.add_series(SeriesKind::Histogram);
        let times: Vec<f64> = (0..BARS).map(|i| 1_000.0 + i as f64 * 60.0).collect();
        let values: Vec<f64> = (0..BARS).map(|i| 10.0 + (i % 5) as f64 * 20.0).collect();
        chart
            .set_series_data(volume, &times, &values, &values, &values, &values)
            .unwrap();
        chart.series_entry_mut(volume).unwrap().visible = false;
        let id = chart
            .add_volume_profile_indicator(
                0,
                volume,
                crate::VolumeProfileIndicatorOptions::default(),
            )
            .unwrap();
        chart.build_frame();
        (chart, volume, id)
    }

    /// A point inside the profile's POC bar, clear of the crosshair action chip at the pane's
    /// right edge.
    fn volume_profile_point(chart: &mut ChartEngine, id: crate::NativePrimitiveId) -> (f64, f64) {
        let profile = chart
            .volume_profile_indicator_snapshot(id)
            .unwrap()
            .profile
            .clone();
        let poc = &profile.rows[profile.poc_index.unwrap()];
        let y = chart
            .series_price_to_coordinate(0, (poc.low + poc.high) / 2.0)
            .unwrap();
        (chart.pane_w - 60.0, y)
    }

    fn overlay_anchor_discs(chart: &mut ChartEngine) -> usize {
        use aeris_charts_core::style::DEFAULT_PRIMARY_RGB;
        use aeris_charts_render::{color::Color, draw_list::Prim};
        let border = Color::rgb(
            DEFAULT_PRIMARY_RGB.0,
            DEFAULT_PRIMARY_RGB.1,
            DEFAULT_PRIMARY_RGB.2,
        );
        chart.build_frame().panes[0]
            .main
            .iter()
            .filter(|prim| matches!(prim, Prim::Circle { fill, .. } if *fill == border))
            .count()
    }

    #[test]
    fn volume_profile_indicator_hovers_selects_and_deletes_like_other_indicators() {
        let (mut chart, _, id) = volume_profile_chart();
        let (x, y) = volume_profile_point(&mut chart, id);
        assert_eq!(chart.volume_profile_indicator_at(x, y), Some(id));

        chart.input_pointer_move(at(x, y), false);
        assert_eq!(chart.input_hover(), ChartHover::VolumeProfile(id));
        assert_eq!(chart.input_cursor(), ChartCursor::Pointer);
        assert_eq!(overlay_anchor_discs(&mut chart), 0);

        click(&mut chart, x, y);
        assert_eq!(chart.selected_volume_profile_indicator(), Some(id));
        assert_eq!(
            chart.selected_series(),
            None,
            "the profile, not its candles, is selected"
        );
        assert!(
            overlay_anchor_discs(&mut chart) >= 3,
            "a selected profile paints selection anchors"
        );

        // Selecting the source series moves the selection off the profile.
        let (sx, sy) = series_point(&chart);
        click(&mut chart, sx, sy);
        assert_eq!(chart.selected_series(), Some(0));
        assert_eq!(chart.selected_volume_profile_indicator(), None);

        click(&mut chart, x, y);
        assert!(chart.input_key_down(ChartKey::Escape, InputModifiers::default(), false, 0.0));
        assert_eq!(chart.selected_volume_profile_indicator(), None);
        assert_eq!(overlay_anchor_discs(&mut chart), 0);

        click(&mut chart, x, y);
        assert!(chart.input_key_down(ChartKey::Delete, InputModifiers::default(), false, 0.0));
        assert!(chart.volume_profile_indicator_options(id).is_none());
        assert_eq!(chart.selected_volume_profile_indicator(), None);
        assert!(
            chart
                .take_input_events()
                .iter()
                .all(|event| !matches!(event, ChartInputEvent::RemoveSeries(_))),
            "the engine owns the profile, so Delete never asks the host to remove its candles"
        );
        chart.input_pointer_move(at(x, y), false);
        assert_ne!(chart.input_hover(), ChartHover::VolumeProfile(id));
    }

    #[test]
    fn hidden_volume_profile_indicator_is_not_hittable() {
        let (mut chart, _, id) = volume_profile_chart();
        let (x, y) = volume_profile_point(&mut chart, id);
        let options = chart.volume_profile_indicator_options(id).unwrap().clone();
        assert!(chart.set_volume_profile_indicator_options(
            id,
            crate::VolumeProfileIndicatorOptions {
                visible: false,
                ..options
            }
        ));
        assert_eq!(chart.volume_profile_indicator_at(x, y), None);
    }

    fn depth_chart() -> (ChartEngine, u64) {
        let mut chart = chart();
        let stream = chart
            .add_depth_stream(
                "input",
                crate::DepthOptions {
                    history_bucket_micros: 60_000_000,
                    ..crate::DepthOptions::default()
                },
            )
            .unwrap();
        let level = |price, size| crate::DepthLevel {
            price,
            size,
            order_count: None,
        };
        // Bar 28 (time 2680) has open 100 / close 101; the bucket 2640..2700 covers the last
        // two thirds of bar 27's slot and the first third of bar 28's.
        chart
            .set_depth_snapshot(
                stream,
                crate::DepthSnapshot {
                    timestamp_micros: 2_680_000_000,
                    sequence: 1,
                    bids: vec![level(99.75, 40.0), level(99.5, 80.0)],
                    asks: vec![level(100.25, 50.0), level(100.5, 60.0), level(110.0, 60.0)],
                },
            )
            .unwrap();
        chart.build_frame();
        (chart, stream)
    }

    /// A point inside the widest painted bar of a depth profile, clear of the pane's right edge.
    fn depth_profile_point(chart: &ChartEngine, id: u64) -> (f64, f64) {
        let (hpr, vpr) = chart.frame_pixel_ratios();
        let pane_w_px = (chart.pane_w * hpr).round().max(1.0) as i32;
        let mut widest: Option<(i32, i32, i32, i32)> = None;
        chart.for_each_depth_profile_bar(&chart.depth_profiles[&id], pane_w_px, hpr, vpr, |bar| {
            let rect = (bar.rect.x, bar.rect.y, bar.rect.w, bar.rect.h);
            if widest.is_none_or(|current| rect.2 > current.2) {
                widest = Some(rect);
            }
        });
        let (x, y, w, h) = widest.expect("the profile paints bars");
        (
            (f64::from(x) + f64::from(w) * 0.25) / hpr,
            (f64::from(y) + f64::from(h) / 2.0) / vpr,
        )
    }

    #[test]
    fn depth_profile_hovers_selects_and_clears_like_other_indicators() {
        let (mut chart, stream) = depth_chart();
        let id = chart
            .add_depth_profile(stream, crate::DepthProfileOptions::default())
            .unwrap();
        chart.build_frame();
        let (x, y) = depth_profile_point(&chart, id);
        assert_eq!(chart.depth_profile_at(x, y), Some(id));

        chart.input_pointer_move(at(x, y), false);
        assert_eq!(chart.input_hover(), ChartHover::DepthProfile(id));
        assert_eq!(chart.input_cursor(), ChartCursor::Pointer);
        assert_eq!(overlay_anchor_discs(&mut chart), 0);

        click(&mut chart, x, y);
        assert_eq!(chart.selected_depth_profile(), Some(id));
        assert_eq!(chart.selected_series(), None);
        assert!(
            overlay_anchor_discs(&mut chart) >= 2,
            "a selected depth profile paints selection anchors"
        );

        // Selecting a series moves the selection off the profile.
        let (sx, sy) = series_point(&chart);
        click(&mut chart, sx, sy);
        assert_eq!(chart.selected_series(), Some(0));
        assert_eq!(chart.selected_depth_profile(), None);

        click(&mut chart, x, y);
        assert_eq!(chart.selected_depth_profile(), Some(id));
        assert_eq!(chart.selected_series(), None);
        assert!(chart.input_key_down(ChartKey::Escape, InputModifiers::default(), false, 0.0));
        assert_eq!(chart.selected_depth_profile(), None);
        assert_eq!(overlay_anchor_discs(&mut chart), 0);

        // Selecting the profile programmatically follows the same exclusive selection.
        chart.set_selected_series(Some(0));
        assert!(chart.set_selected_depth_profile(Some(id)));
        assert_eq!(chart.selected_series(), None);
        assert!(!chart.set_selected_depth_profile(Some(id + 99)));

        assert!(chart.remove_depth_profile(id));
        assert_eq!(chart.selected_depth_profile(), None);
        assert_eq!(overlay_anchor_discs(&mut chart), 0);
        chart.input_pointer_move(at(x, y), false);
        assert_ne!(chart.input_hover(), ChartHover::DepthProfile(id));
    }

    #[test]
    fn delete_keeps_a_selected_depth_profile() {
        let (mut chart, stream) = depth_chart();
        let id = chart
            .add_depth_profile(stream, crate::DepthProfileOptions::default())
            .unwrap();
        chart.build_frame();
        let (x, y) = depth_profile_point(&chart, id);
        click(&mut chart, x, y);
        assert_eq!(chart.selected_depth_profile(), Some(id));
        chart.take_input_events();

        for key in [ChartKey::Delete, ChartKey::Backspace] {
            assert!(!chart.input_key_down(key, InputModifiers::default(), false, 0.0));
            assert!(
                chart.depth_profile_ids(0).contains(&id),
                "{key:?} keeps the profile"
            );
            assert_eq!(chart.selected_depth_profile(), Some(id));
            assert!(
                chart
                    .take_input_events()
                    .iter()
                    .all(|event| !matches!(event, ChartInputEvent::RemoveSeries(_))),
                "{key:?} on a depth profile never asks the host to remove a series"
            );
        }
    }

    /// The alpha of the heatmap image painted under `(x, y)` (chart CSS px), if any.
    fn heatmap_alpha_at(chart: &mut ChartEngine, x: f64, y: f64) -> Option<u8> {
        use aeris_charts_render::draw_list::Prim;
        let (hpr, vpr) = chart.frame_pixel_ratios();
        let (px, py) = ((x * hpr) as f32, (y * vpr) as f32);
        chart.build_frame().panes[0].under.iter().find_map(|prim| {
            let Prim::Image {
                image,
                source,
                rect,
                ..
            } = prim
            else {
                return None;
            };
            let [left, top, width, height] = *rect;
            if px < left || px >= left + width || py < top || py >= top + height {
                return None;
            }
            let [sx, sy, sw, sh] = *source;
            let column =
                ((sx + (px - left) / width * sw) as u32).min(image.width.saturating_sub(1));
            let row = ((sy + (py - top) / height * sh) as u32).min(image.height.saturating_sub(1));
            image
                .pixels
                .get((row as usize * image.width as usize + column as usize) * 4 + 3)
                .copied()
        })
    }

    #[test]
    fn depth_heatmap_is_never_hovered_or_selected() {
        let (mut chart, stream) = depth_chart();
        chart
            .add_depth_heatmap(
                stream,
                crate::DepthHeatmapOptions {
                    price_min: 99.0,
                    price_max: 111.0,
                    maximum_size: 100.0,
                    ..crate::DepthHeatmapOptions::default()
                },
            )
            .unwrap();
        chart.build_frame();
        let price_y =
            |chart: &ChartEngine, price| chart.series_price_to_coordinate(0, price).unwrap();
        // The resting ask at 110 sits above every candle (highs reach 109), so only the heatmap
        // is painted there.
        let left = chart.depth_time_coordinate(2_640_000_000).unwrap() + 0.5;
        let cell = (left, price_y(&chart, 110.0));
        assert_eq!(chart.hit_test_series(cell.0, cell.1), None);
        assert!(
            heatmap_alpha_at(&mut chart, cell.0, cell.1).is_some_and(|alpha| alpha != 0),
            "the probe lands on a painted heatmap cell"
        );

        chart.input_pointer_move(at(cell.0, cell.1), false);
        assert_eq!(chart.input_hover(), ChartHover::None);
        assert_eq!(chart.input_cursor(), ChartCursor::Crosshair);

        click(&mut chart, cell.0, cell.1);
        assert_eq!(chart.selected_series(), None);
        assert_eq!(chart.selected_depth_profile(), None);
        assert_eq!(overlay_anchor_discs(&mut chart), 0, "nothing is selected");

        // A candle painted over the heatmap is still selected normally. The bucket ends a
        // third of the way into bar 28, so probe the candle body left of its center.
        let candle = (
            chart.time_scale.index_to_coordinate(28) - chart.time_scale.bar_spacing() * 0.25,
            price_y(&chart, 100.5),
        );
        assert_eq!(chart.hit_test_series(candle.0, candle.1), Some(0));
        assert!(heatmap_alpha_at(&mut chart, candle.0, candle.1).is_some_and(|alpha| alpha != 0));
        chart.input_pointer_move(at(candle.0, candle.1), false);
        assert_eq!(chart.input_hover(), ChartHover::Series(0));
        click(&mut chart, candle.0, candle.1);
        assert_eq!(chart.selected_series(), Some(0));
    }

    #[test]
    fn host_primitive_cursor_obeys_engine_press_priority_and_clears_on_cancel() {
        let mut chart = chart();
        let (x, y) = empty_pane_point(&chart);
        chart.input_pointer_move(at(x, y), false);
        assert_eq!(chart.input_cursor(), ChartCursor::Crosshair);
        let primitive = HostPrimitiveHit {
            series: None,
            layer: HostPrimitiveLayer::Normal,
            cursor: true,
        };
        assert_eq!(
            chart.resolve_pointer_hover(x, y, Some(primitive)),
            ChartHover::HostPrimitive(primitive)
        );
        assert_eq!(chart.input_cursor(), ChartCursor::HostPrimitive);
        chart.input_pointer_down(at(x, y), 1);
        chart.input_pointer_move(at(x + 30.0, y), true);
        assert_eq!(chart.input_cursor(), ChartCursor::Grabbing);
        chart.input_cancel();
        assert_eq!(chart.input_cursor(), ChartCursor::Crosshair);
    }

    #[test]
    fn pane_drag_pans_only_past_the_shared_threshold_and_a_click_selects() {
        let mut chart = chart();
        let (x, y) = empty_pane_point(&chart);
        let start = chart.scroll_position();

        chart.input_pointer_down(at(x, y), 1);
        chart.input_pointer_move(at(x + 2.0, y), true);
        assert_eq!(
            chart.scroll_position(),
            start,
            "below the 5 px slop nothing pans"
        );
        chart.input_pointer_move(at(x + 30.0, y), true);
        chart.input_pointer_move(at(x + 60.0, y), true);
        assert_ne!(chart.scroll_position(), start);
        assert_eq!(chart.input_cursor(), ChartCursor::Grabbing);
        chart.input_pointer_up(at(x + 60.0, y));
        assert_eq!(chart.selected_series(), None, "a drag is not a click");

        let (sx, sy) = series_point(&chart);
        click(&mut chart, sx, sy);
        assert_eq!(chart.selected_series(), Some(0));
        chart.input_pointer_move(at(sx, sy), false);
        assert_eq!(chart.input_cursor(), ChartCursor::Pointer);
        let (ex, ey) = empty_pane_point(&chart);
        click(&mut chart, ex, ey);
        assert_eq!(chart.selected_series(), None);
    }

    #[test]
    fn repeated_platform_pointer_presses_resolve_double_click_without_dom_click_policy() {
        let mut chart = chart();
        let (x, y) = empty_pane_point(&chart);
        let sample = |timestamp_ms| PointerInput {
            timestamp_ms,
            ..at(x, y)
        };
        chart.input_pointer_down(sample(100.0), 1);
        chart.input_pointer_up(sample(101.0));
        assert_eq!(
            chart.take_input_events(),
            vec![ChartInputEvent::Click { x, y }]
        );
        chart.input_pointer_down(sample(200.0), 1);
        chart.input_pointer_up(sample(201.0));
        assert_eq!(
            chart.take_input_events(),
            vec![ChartInputEvent::DoubleClick { x, y }]
        );
    }

    #[test]
    fn double_click_on_a_drawing_requests_its_settings_but_empty_space_does_not() {
        let mut chart = chart();
        chart.set_drawing_tool(Some(DrawingKind::HorizontalLine), None, None);
        click(&mut chart, 200.0, 150.0);
        let id = chart.drawings()[0].id;
        chart.take_input_events();
        let sample = |x, y, timestamp_ms| PointerInput {
            timestamp_ms,
            ..at(x, y)
        };
        chart.input_pointer_down(sample(260.0, 150.0, 1_000.0), 1);
        chart.input_pointer_up(sample(260.0, 150.0, 1_001.0));
        chart.input_pointer_down(sample(260.0, 150.0, 1_100.0), 2);
        chart.input_pointer_up(sample(260.0, 150.0, 1_101.0));
        let events = chart.take_input_events();
        assert!(
            events.contains(&ChartInputEvent::DrawingSettingsRequested(id)),
            "{events:?}"
        );

        let (x, y) = empty_pane_point(&chart);
        chart.input_pointer_down(sample(x, y, 5_000.0), 1);
        chart.input_pointer_up(sample(x, y, 5_001.0));
        chart.input_pointer_down(sample(x, y, 5_100.0), 2);
        chart.input_pointer_up(sample(x, y, 5_101.0));
        assert!(
            chart
                .take_input_events()
                .iter()
                .all(|event| !matches!(event, ChartInputEvent::DrawingSettingsRequested(_)))
        );
    }

    #[test]
    fn a_second_press_at_the_same_anchor_can_drag_on_every_host() {
        let mut chart = chart();
        chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None);
        click(&mut chart, 120.0, 120.0);
        click(&mut chart, 300.0, 220.0);
        let id = chart.drawings()[0].id;
        let sample = |x, y, timestamp_ms| PointerInput {
            timestamp_ms,
            ..at(x, y)
        };
        chart.input_pointer_down(sample(120.0, 120.0, 100.0), 1);
        chart.input_pointer_up(sample(120.0, 120.0, 101.0));
        let before = chart.drawing(id).unwrap().points.clone();
        chart.input_pointer_down(sample(120.0, 120.0, 200.0), 2);
        chart.input_pointer_move(sample(150.0, 90.0, 210.0), true);
        chart.input_pointer_up(sample(150.0, 90.0, 220.0));
        assert_ne!(chart.drawing(id).unwrap().points, before);
    }

    #[test]
    fn control_drag_on_empty_pane_box_selects_touched_drawings_for_group_delete() {
        let mut chart = chart();
        for (from, to) in [
            ((120.0, 120.0), (300.0, 220.0)),
            ((120.0, 300.0), (300.0, 400.0)),
        ] {
            chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None);
            click(&mut chart, from.0, from.1);
            click(&mut chart, to.0, to.1);
        }
        let mut ids = chart.drawings().iter().map(|d| d.id).collect::<Vec<_>>();
        ids.sort_unstable();
        assert_eq!(ids.len(), 2);
        let before = chart.drawings().to_vec();
        chart.set_selected_drawing(None);
        let scroll = chart.scroll_position();
        let held = |x: f64, y: f64, timestamp_ms: f64, meta: bool| PointerInput {
            modifiers: InputModifiers {
                control: !meta,
                meta,
                ..InputModifiers::default()
            },
            timestamp_ms,
            ..at(x, y)
        };

        // A box crossing both lines, started on empty pane, selects both without panning.
        chart.input_pointer_down(held(190.0, 100.0, 1_000.0, false), 1);
        chart.input_pointer_move(held(200.0, 200.0, 1_010.0, false), true);
        chart.input_pointer_move(held(230.0, 380.0, 1_020.0, false), true);
        chart.input_pointer_up(held(230.0, 380.0, 1_030.0, false));
        assert_eq!(chart.selected_drawings(), ids.as_slice());
        assert_eq!(chart.scroll_position(), scroll);
        assert_eq!(chart.drawings(), before.as_slice(), "nothing moved");

        // Delete removes the whole selection; one undo restores it, still selected.
        assert!(chart.input_key_down(ChartKey::Delete, InputModifiers::default(), false, 0.0));
        assert!(chart.drawings().is_empty());
        assert!(chart.input_key_down(
            ChartKey::Undo,
            InputModifiers {
                control: true,
                ..InputModifiers::default()
            },
            false,
            0.0
        ));
        assert_eq!(chart.drawings(), before.as_slice());
        assert_eq!(chart.selected_drawings(), ids.as_slice());

        // ⌘ works the same; a box over empty space clears the selection.
        chart.input_pointer_down(held(500.0, 60.0, 5_000.0, true), 1);
        chart.input_pointer_move(held(540.0, 80.0, 5_010.0, true), true);
        chart.input_pointer_move(held(560.0, 90.0, 5_020.0, true), true);
        chart.input_pointer_up(held(560.0, 90.0, 5_030.0, true));
        assert!(chart.selected_drawings().is_empty());

        // Escape abandons an open box.
        chart.set_selected_drawings(&ids);
        chart.input_pointer_down(held(500.0, 60.0, 9_000.0, false), 1);
        chart.input_pointer_move(held(560.0, 90.0, 9_010.0, false), true);
        chart.input_key_down(ChartKey::Escape, InputModifiers::default(), false, 9_015.0);
        chart.input_pointer_up(held(560.0, 90.0, 9_020.0, false));
        assert!(chart.drawing_marquee.is_none());
    }

    #[test]
    fn control_click_on_empty_pane_without_movement_is_a_plain_click() {
        let mut chart = chart();
        chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None);
        click(&mut chart, 120.0, 120.0);
        click(&mut chart, 300.0, 220.0);
        let id = chart.drawings()[0].id;
        chart.set_selected_drawing(Some(id));
        let held = PointerInput {
            modifiers: InputModifiers {
                control: true,
                ..InputModifiers::default()
            },
            ..at(500.0, 60.0)
        };
        chart.input_pointer_down(held, 1);
        chart.input_pointer_up(held);
        assert!(chart.drawing_marquee.is_none());
        assert!(
            chart.selected_drawings().is_empty(),
            "a click on empty pane deselects as usual"
        );
    }
    #[test]
    fn control_drag_duplicates_a_drawing_as_one_undoable_creation() {
        let mut chart = chart();
        chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None);
        click(&mut chart, 120.0, 120.0);
        click(&mut chart, 300.0, 220.0);
        let source = chart.drawings()[0].clone();
        chart.take_input_events();
        let held = |x: f64, y: f64, timestamp_ms: f64, meta: bool| PointerInput {
            modifiers: InputModifiers {
                control: !meta,
                meta,
                ..InputModifiers::default()
            },
            timestamp_ms,
            ..at(x, y)
        };

        // Ctrl-click without movement neither duplicates nor moves anything.
        chart.input_pointer_down(held(210.0, 170.0, 1_000.0, false), 1);
        chart.input_pointer_move(held(211.0, 170.0, 1_010.0, false), true);
        chart.input_pointer_up(held(211.0, 170.0, 1_020.0, false));
        assert_eq!(chart.drawings().len(), 1);
        assert_eq!(chart.drawings()[0].points, source.points);
        chart.take_input_events();

        // Ctrl/⌘ + drag leaves the source in place and drops a selected copy on top.
        for (step, meta) in [(0.0, false), (1.0, true)] {
            let t = 5_000.0 + step * 1_000.0;
            chart.input_pointer_down(held(210.0, 170.0, t, meta), 1);
            assert_eq!(chart.drawings().len(), 2 + step as usize);
            chart.input_pointer_move(held(210.0, 210.0, t + 10.0, meta), true);
            chart.input_pointer_move(held(210.0, 240.0, t + 20.0, meta), true);
            chart.input_pointer_up(held(210.0, 240.0, t + 30.0, meta));
        }
        let drawings = chart.drawings();
        assert_eq!(drawings.len(), 3);
        assert_eq!(drawings[0], source, "the source drawing never moves");
        let copy = drawings[2].clone();
        assert_eq!(chart.selected_drawing(), Some(copy.id));
        assert_eq!(copy.kind, source.kind);
        assert!(copy.z_order > source.z_order, "the copy stacks on top");
        assert_eq!(copy.points[0].logical, source.points[0].logical);
        assert!(copy.points[0].price < source.points[0].price);
        assert!(
            chart
                .take_input_events()
                .contains(&ChartInputEvent::DrawingCreated(copy.id))
        );

        // Each duplicate is exactly one undo step.
        assert!(chart.undo());
        assert_eq!(chart.drawings().len(), 2);
        assert!(chart.drawing(copy.id).is_none());

        // An interrupted duplicate drag leaves no copy behind.
        chart.input_pointer_down(held(210.0, 170.0, 9_000.0, false), 1);
        chart.input_pointer_move(held(210.0, 240.0, 9_010.0, false), true);
        assert_eq!(chart.drawings().len(), 3);
        chart.input_cancel();
        assert_eq!(chart.drawings().len(), 2);
        assert_eq!(chart.drawings()[0], source);
    }

    #[test]
    fn completing_a_drawing_waits_for_pointer_motion_before_hover_promotion() {
        let mut chart = chart();
        chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None);
        click(&mut chart, 120.0, 120.0);
        click(&mut chart, 300.0, 220.0);
        let id = chart.drawings()[0].id;
        assert_ne!(chart.hovered_drawing(), Some(id));
        chart.input_pointer_move(at(300.0, 220.0), false);
        assert_eq!(chart.hovered_drawing(), Some(id));
    }

    #[test]
    fn separator_resize_reports_one_panes_resized_and_its_share_rebuilds_a_new_chart() {
        let mut chart = chart();
        chart.add_rsi(0, 2).expect("valid rsi");
        relayout(&mut chart);
        let default_share = chart.pane_height_share(1).unwrap();
        assert!((default_share - crate::SEPARATE_INDICATOR_PANE_STRETCH).abs() < 1e-9);
        assert_eq!(chart.pane_height_share(0), None);
        assert_eq!(chart.pane_height_share(2), None);
        let _ = chart.take_input_events();

        let separator = chart.panes[1].top;
        drag(&mut chart, (200.0, separator), (200.0, separator + 30.0));
        relayout(&mut chart);
        let events = chart.take_input_events();
        assert_eq!(
            events
                .iter()
                .filter(|event| **event == ChartInputEvent::PanesResized)
                .count(),
            1,
            "a drag coalesces into one notice: {events:?}"
        );
        let resized_share = chart.pane_height_share(1).unwrap();
        assert!(resized_share < default_share, "the pane below shrank");
        let resized_ratio = chart.panes[1].height / chart.panes[0].height;

        // A rebuilt chart (for example after an interval switch) restores the persisted share.
        let mut rebuilt = self::chart();
        rebuilt.add_rsi(0, 2).expect("valid rsi");
        assert!(rebuilt.set_pane_height_share(1, resized_share));
        assert!(
            !rebuilt.set_pane_height_share(1, resized_share),
            "unchanged"
        );
        relayout(&mut rebuilt);
        let rebuilt_ratio = rebuilt.panes[1].height / rebuilt.panes[0].height;
        assert!((rebuilt_ratio - resized_ratio).abs() < 1e-6);

        assert!(
            !rebuilt.set_pane_height_share(0, 0.5),
            "the main pane is the reference"
        );
        assert!(!rebuilt.set_pane_height_share(2, 0.5));
        assert!(!rebuilt.set_pane_height_share(1, f64::NAN));
        assert!(rebuilt.set_pane_height_share(1, 1_000.0));
        assert_eq!(
            rebuilt.pane_height_share(1),
            Some(crate::MAX_PANE_HEIGHT_SHARE)
        );

        let none = InputModifiers::default();
        let _ = rebuilt.take_input_events();
        assert!(rebuilt.input_target_key_down(
            ChartFocusTarget::Separator(0),
            ChartKey::Home,
            none
        ));
        assert_eq!(
            rebuilt.take_input_events(),
            vec![ChartInputEvent::PanesResized]
        );
    }

    #[test]
    fn chrome_regions_own_their_cursor_gesture_and_double_click_reset() {
        let mut chart = chart();
        chart.add_pane(true).unwrap();
        relayout(&mut chart);
        let separator = chart.panes[1].top;

        chart.input_pointer_move(at(200.0, separator), false);
        assert_eq!(chart.input_cursor(), ChartCursor::ResizeRow);
        assert_eq!(chart.separator_hover(), Some(0));
        assert_eq!(chart.crosshair, None, "the divider is chrome, not a price");
        let stretch = chart.panes[0].stretch_factor;
        drag(&mut chart, (200.0, separator), (200.0, separator + 40.0));
        assert!(chart.panes[0].stretch_factor > stretch);
        assert_eq!(chart.input.take_frame_invalidation(), (true, true));

        let time_y = chart.pane_h + 4.0;
        chart.input_pointer_move(at(200.0, time_y), false);
        assert_eq!(chart.input_cursor(), ChartCursor::ResizeHorizontal);
        let spacing = chart.bar_spacing();
        drag(&mut chart, (200.0, time_y), (120.0, time_y));
        assert_ne!(chart.bar_spacing(), spacing);

        let axis_x = chart.pane_w + 10.0;
        assert!(matches!(
            chart.region_at(axis_x, 100.0),
            ChartRegion::PriceAxis { pane: 0, .. }
        ));
        drag(&mut chart, (axis_x, 100.0), (axis_x, 160.0));
        assert_eq!(
            chart.price_scale_auto_scale_for(0, PriceScaleTarget::Right),
            Some(false)
        );
        chart.input_pointer_down(at(axis_x, 100.0), 2);
        chart.input_pointer_up(at(axis_x, 100.0));
        assert_eq!(
            chart.price_scale_auto_scale_for(0, PriceScaleTarget::Right),
            Some(true)
        );
    }

    #[test]
    fn axis_drags_keep_the_crosshair_hidden_from_press_to_release() {
        let mut chart = chart();
        relayout(&mut chart);
        let axis_x = chart.pane_w + 10.0;
        let time_y = chart.pane_h + 4.0;
        for (press, travel) in [
            (
                (axis_x, 100.0),
                [(axis_x, 160.0), (200.0, 160.0), (axis_x, 120.0)],
            ),
            (
                (200.0, time_y),
                [(120.0, time_y), (120.0, 100.0), (160.0, time_y)],
            ),
        ] {
            chart.input_pointer_move(at(200.0, 100.0), false);
            assert!(chart.crosshair.is_some(), "the plot shows the crosshair");
            chart.input_pointer_move(at(press.0, press.1), false);
            assert_eq!(chart.crosshair, None, "an axis strip hides it");
            chart.input_pointer_down(at(press.0, press.1), 1);
            assert_eq!(
                chart.crosshair, None,
                "pressing the axis must not pin it to the plot edge"
            );
            for (x, y) in travel {
                chart.input_pointer_move(at(x, y), true);
                assert_eq!(
                    chart.crosshair, None,
                    "the axis drag stays crosshair-free over the plot"
                );
            }
            chart.input_pointer_up(at(travel[2].0, travel[2].1));
            assert_eq!(
                chart.crosshair, None,
                "release over the axis leaves it hidden"
            );
        }
    }

    #[test]
    fn separator_reversal_uses_the_original_grab_point_after_clamping() {
        let mut chart = chart();
        chart.add_pane(true).unwrap();
        // An even split leaves room to drag past the clamp and back.
        assert!(chart.set_pane_height_share(1, 1.0));
        relayout(&mut chart);
        let start = chart.panes[1].top;
        chart.input_pointer_down(at(200.0, start), 1);
        chart.input_pointer_move(at(200.0, start + 300.0), true);
        relayout(&mut chart);
        let clamped = chart.panes[1].top;
        chart.input_pointer_move(at(200.0, start + 100.0), true);
        relayout(&mut chart);
        assert!(clamped > start + 100.0);
        assert!((chart.panes[1].top - (start + 100.0)).abs() < 1e-6);
        chart.input_pointer_up(at(200.0, start + 100.0));
    }

    #[test]
    fn touch_separator_hit_uses_the_shared_hit_profile() {
        let mut chart = chart();
        chart.add_pane(true).unwrap();
        relayout(&mut chart);
        let separator = chart.panes[1].top;
        let touch = PointerInput {
            device: InputDevice::Touch,
            x: 200.0,
            y: separator + 10.0,
            ..PointerInput::default()
        };
        assert_eq!(chart.region_at(touch.x, touch.y), ChartRegion::Pane);
        chart.input_pointer_down(touch, 1);
        assert!(matches!(
            chart.input.press,
            Some(Press {
                mode: PressMode::Separator { .. },
                ..
            })
        ));
        chart.input_cancel();
    }

    #[test]
    fn freehand_tools_stay_armed_until_a_secondary_click() {
        for kind in [DrawingKind::Brush, DrawingKind::Highlighter] {
            let mut chart = chart();
            assert!(chart.set_drawing_tool(Some(kind), None, None));
            drag(&mut chart, (120.0, 120.0), (220.0, 180.0));
            drag(&mut chart, (260.0, 140.0), (360.0, 200.0));
            let events = chart.take_input_events();
            let created = events
                .iter()
                .filter(|event| matches!(event, ChartInputEvent::DrawingCreated(_)))
                .count();
            assert_eq!(created, 2, "{kind:?} draws stroke after stroke: {events:?}");
            assert_eq!(chart.active_drawing_tool(), Some(kind));
            assert_eq!(chart.input_cursor(), ChartCursor::Crosshair);

            chart.input_context_menu(300.0, 200.0);
            assert_eq!(chart.active_drawing_tool(), None);
            assert!(
                !chart
                    .take_input_events()
                    .iter()
                    .any(|event| matches!(event, ChartInputEvent::ContextMenu(_))),
                "the disarming secondary click opens no menu"
            );
            chart.input_context_menu(300.0, 200.0);
            assert!(matches!(
                chart.take_input_events()[..],
                [ChartInputEvent::ContextMenu(_)]
            ));
        }
    }

    #[test]
    fn drawing_tools_place_drag_and_delete_through_the_engine() {
        let mut chart = chart();
        assert!(chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None));
        let revision = chart.drawing_revision();
        click(&mut chart, 120.0, 120.0);
        chart.input_pointer_move(at(300.0, 220.0), false);
        assert_eq!(chart.input_cursor(), ChartCursor::Crosshair);
        click(&mut chart, 300.0, 220.0);
        let events = chart.take_input_events();
        let [ChartInputEvent::DrawingCreated(id)] = events[..] else {
            panic!("one drawing was created: {events:?}");
        };
        assert_eq!(chart.active_drawing_tool(), None, "one-shot tools disarm");
        assert!(chart.drawing_revision() > revision);

        let before = chart.drawing(id).unwrap().points.clone();
        chart.input_pointer_move(at(210.0, 170.0), false);
        assert_ne!(chart.input_cursor(), ChartCursor::Crosshair);
        let revision = chart.drawing_revision();
        drag(&mut chart, (210.0, 170.0), (250.0, 120.0));
        assert_ne!(chart.drawing(id).unwrap().points, before);
        assert!(chart.drawing_revision() > revision);

        chart.set_selected_drawing(Some(id));
        assert!(chart.input_key_down(ChartKey::Delete, InputModifiers::default(), false, 0.0));
        assert!(chart.drawing(id).is_none());
        assert!(chart.can_undo());
    }

    #[test]
    fn locked_drawings_select_but_never_drag() {
        let mut chart = chart();
        chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None);
        click(&mut chart, 120.0, 120.0);
        click(&mut chart, 300.0, 220.0);
        let id = chart.drawings()[0].id;
        assert!(chart.set_drawing_locked(id, true));
        let before = chart.drawing(id).unwrap().points.clone();
        drag(&mut chart, (210.0, 170.0), (250.0, 120.0));
        assert_eq!(chart.drawing(id).unwrap().points, before);
        assert_eq!(chart.selected_drawing(), Some(id));
    }

    #[test]
    fn a_hidden_drawing_layer_never_hovers_drags_or_selects_through_input() {
        let mut chart = chart();
        chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None);
        click(&mut chart, 120.0, 120.0);
        click(&mut chart, 300.0, 220.0);
        let id = chart.drawings()[0].id;
        let before = chart.drawing(id).unwrap().points.clone();

        // Hiding mid-drag abandons the drag at its start and releases the hover.
        chart.input_pointer_down(at(210.0, 170.0), 1);
        chart.input_pointer_move(at(260.0, 100.0), true);
        assert!(chart.drawing_drag_active());
        assert!(chart.set_drawings_hidden(true));
        assert!(!chart.drawing_drag_active());
        assert_eq!(chart.drawing(id).unwrap().points, before);
        chart.input_pointer_up(at(260.0, 100.0));

        chart.input_pointer_move(at(210.0, 170.0), false);
        assert!(!matches!(chart.input_hover(), ChartHover::Drawing { .. }));
        drag(&mut chart, (210.0, 170.0), (250.0, 120.0));
        assert_eq!(
            chart.drawing(id).unwrap().points,
            before,
            "the press pans instead"
        );
        click(&mut chart, 210.0, 170.0);
        assert_eq!(chart.selected_drawing(), None);
        assert!(!chart.input_target_key_down(
            ChartFocusTarget::Drawing(id),
            ChartKey::Enter,
            InputModifiers::default()
        ));

        assert!(chart.set_drawings_hidden(false));
        // The pan above moved the line on screen; hover it where it is now.
        let (x, y) = chart.drawing_point_to_coordinate(id, 0).unwrap();
        chart.input_pointer_move(at(x, y), false);
        assert!(matches!(chart.input_hover(), ChartHover::Drawing { .. }));
    }

    #[test]
    fn interrupted_drawing_drag_restores_its_start() {
        let mut chart = chart();
        chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None);
        click(&mut chart, 120.0, 120.0);
        click(&mut chart, 300.0, 220.0);
        let id = chart.drawings()[0].id;
        let before = chart.drawing(id).unwrap().points.clone();
        chart.input_pointer_down(at(210.0, 170.0), 1);
        chart.input_pointer_move(at(260.0, 100.0), true);
        chart.input_cancel();
        assert_eq!(chart.drawing(id).unwrap().points, before);
        assert_eq!(chart.input_cursor(), ChartCursor::Crosshair);
    }

    #[test]
    fn motion_after_a_lost_release_abandons_the_gesture_and_hovers() {
        let mut chart = chart();
        chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None);
        click(&mut chart, 120.0, 120.0);
        click(&mut chart, 300.0, 220.0);
        let id = chart.drawings()[0].id;
        let before = chart.drawing(id).unwrap().points.clone();
        chart.input_pointer_down(at(210.0, 170.0), 1);
        chart.input_pointer_move(at(260.0, 100.0), true);
        // The release happened outside the window; the next sample arrives with no button held.
        chart.input_pointer_move(at(400.0, 300.0), false);
        assert_eq!(chart.drawing(id).unwrap().points, before);
        assert!(!chart.drawing_drag_active());
        assert_eq!(chart.crosshair, Some((400.0, 300.0)));
        assert_ne!(chart.input_cursor(), ChartCursor::Grabbing);
    }

    #[test]
    fn a_foreign_pointer_cannot_move_release_or_cancel_the_captured_press() {
        let mut chart = chart();
        let start = chart.scroll_position();
        chart.input_pointer_down(
            PointerInput {
                id: 7,
                ..at(200.0, 200.0)
            },
            1,
        );
        chart.input_pointer_move(
            PointerInput {
                id: 9,
                ..at(230.0, 200.0)
            },
            false,
        );
        chart.input_pointer_up(PointerInput {
            id: 9,
            ..at(230.0, 200.0)
        });
        chart.input_cancel_pointer(9);
        chart.input_pointer_move(
            PointerInput {
                id: 7,
                ..at(220.0, 200.0)
            },
            true,
        );
        chart.input_pointer_move(
            PointerInput {
                id: 7,
                ..at(250.0, 200.0)
            },
            true,
        );
        assert_ne!(chart.scroll_position(), start);
        chart.input_cancel_pointer(7);
        assert_ne!(chart.input_cursor(), ChartCursor::Grabbing);
    }

    #[test]
    fn keyboard_bindings_navigate_and_escape_disarms() {
        let mut chart = chart();
        let none = InputModifiers::default();
        chart.set_drawing_tool(Some(DrawingKind::Rectangle), None, None);
        assert!(chart.input_key_down(ChartKey::Escape, none, false, 0.0));
        assert_eq!(chart.active_drawing_tool(), None);

        let start = chart.scroll_position();
        assert!(chart.input_key_down(ChartKey::PageUp, none, false, 0.0));
        assert!(chart.scroll_position() < start);
        let older = chart.scroll_position();
        assert!(chart.input_key_down(ChartKey::PageDown, none, false, 0.0));
        assert!(chart.scroll_position() > older);
        assert!(chart.input_key_down(ChartKey::End, none, false, 0.0));
        assert!(chart.is_at_latest());

        assert!(chart.input_key_down(ChartKey::ArrowLeft, none, false, 0.0));
        assert!(chart.input_animating());
        chart.input_tick(500.0);
        assert!(chart.scroll_position() < 0.0);
        assert!(chart.input_key_up(ChartKey::ArrowLeft));
        assert!(!chart.input_animating());

        let spacing = chart.bar_spacing();
        assert!(chart.input_key_down(ChartKey::ZoomIn, none, false, 0.0));
        assert!(chart.bar_spacing() > spacing);
        let zoomed = chart.bar_spacing();
        assert!(chart.input_key_down(ChartKey::ZoomOut, none, false, 0.0));
        assert!(chart.bar_spacing() < zoomed);
        chart.set_bar_spacing(20.0);
        chart.set_price_scale_visible_range_for(0, PriceScaleTarget::Right, 80.0, 120.0);
        assert_eq!(
            chart.price_scale_auto_scale_for(0, PriceScaleTarget::Right),
            Some(false)
        );
        assert!(chart.input_key_down(ChartKey::Home, none, false, 0.0));
        assert_eq!(chart.bar_spacing(), 6.0);
        assert_eq!(
            chart.price_scale_auto_scale_for(0, PriceScaleTarget::Right),
            Some(true),
            "Home resets the price scales as well as the time scale"
        );
        for key in [ChartKey::ArrowUp, ChartKey::ArrowDown, ChartKey::Tab] {
            assert!(
                !chart.input_key_down(key, none, false, 0.0),
                "{key:?} does nothing chart-wide without a selected drawing"
            );
        }
    }

    #[test]
    fn an_empty_trend_line_shows_its_text_prompt_on_selection_and_edits_on_the_next_click() {
        let mut chart = chart();
        let id = chart
            .add_drawing(
                DrawingKind::TrendLine,
                0,
                vec![
                    DrawingPoint {
                        logical: 10.0,
                        price: 104.0,
                    },
                    DrawingPoint {
                        logical: 40.0,
                        price: 104.0,
                    },
                ],
                Some(r#"{"text_h_align":"center","text_v_align":"middle"}"#),
            )
            .unwrap();
        chart.set_selected_drawing(None);
        chart.build_frame();
        let (x, y) = chart.drawing_text_coordinate(id).unwrap();

        chart.input_pointer_move(at(x, y), false);
        assert_eq!(
            chart.drawing_text_hit_at(x, y),
            None,
            "hover reveals no prompt"
        );
        assert_eq!(chart.line_text_prompt(), None);
        click(&mut chart, x, y);
        assert_eq!(chart.selected_drawing(), Some(id));
        assert_eq!(chart.line_text_prompt(), Some(id));
        assert!(
            chart.drawing_text_edit().is_none(),
            "the selecting click only reveals the prompt"
        );
        click(&mut chart, x, y);
        assert!(
            chart.drawing_text_edit().is_some(),
            "the prompt click edits"
        );
    }

    #[test]
    fn arrows_move_the_selected_drawing_instead_of_panning() {
        let mut chart = chart();
        let none = InputModifiers::default();
        let shift = InputModifiers {
            shift: true,
            ..InputModifiers::default()
        };
        chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None);
        click(&mut chart, 120.0, 120.0);
        click(&mut chart, 300.0, 220.0);
        let id = chart.drawings()[0].id;
        chart.set_selected_drawing(Some(id));
        let original = chart.drawing(id).unwrap().points.clone();
        let scroll = chart.scroll_position();

        assert!(chart.input_key_down(ChartKey::ArrowRight, none, false, 0.0));
        assert!(chart.input_key_down(ChartKey::ArrowRight, none, true, 30.0));
        assert!(
            !chart.input_animating(),
            "a selected drawing owns the arrows"
        );
        assert!(chart.input_key_up(ChartKey::ArrowRight));
        let moved = chart.drawing(id).unwrap().points.clone();
        assert_eq!(moved[0].logical, original[0].logical + 2.0);
        assert_eq!(moved[1].logical, original[1].logical + 2.0);
        assert_eq!(moved[0].price, original[0].price);

        assert!(chart.input_key_down(ChartKey::ArrowUp, shift, false, 0.0));
        assert!(chart.input_key_up(ChartKey::ArrowUp));
        let raised = chart.drawing(id).unwrap().points.clone();
        assert!(raised[0].price > moved[0].price);
        assert_eq!(raised[0].logical, moved[0].logical);
        assert_eq!(chart.scroll_position(), scroll, "the chart never pans");

        assert!(chart.undo());
        assert_eq!(chart.drawing(id).unwrap().points, moved);
        assert!(chart.undo());
        assert_eq!(
            chart.drawing(id).unwrap().points,
            original,
            "a held arrow is one undo entry"
        );

        chart.set_drawing_locked(id, true);
        assert!(!chart.input_key_down(ChartKey::ArrowUp, none, false, 0.0));
        assert!(chart.input_key_down(ChartKey::ArrowLeft, none, false, 0.0));
        assert!(
            chart.input_animating(),
            "a locked drawing leaves Left/Right to panning"
        );
        assert!(chart.input_key_up(ChartKey::ArrowLeft));
        assert_eq!(chart.drawing(id).unwrap().points, original);
    }

    #[test]
    fn keys_outside_the_binding_table_are_left_to_the_host() {
        let mut chart = chart();
        let alt = InputModifiers {
            alt: true,
            ..InputModifiers::default()
        };
        let control = InputModifiers {
            control: true,
            ..InputModifiers::default()
        };
        let start = chart.scroll_position();
        assert!(!chart.input_key_down(ChartKey::ArrowLeft, alt, false, 0.0));
        assert!(!chart.input_animating());
        assert!(!chart.input_key_down(ChartKey::PageUp, control, false, 0.0));
        assert_eq!(chart.scroll_position(), start);

        chart.set_drawing_tool(Some(DrawingKind::Path), None, None);
        click(&mut chart, 120.0, 120.0);
        click(&mut chart, 200.0, 160.0);
        assert!(!chart.input_key_down(ChartKey::Enter, alt, false, 0.0));
        assert!(!chart.input_key_down(ChartKey::Escape, alt, false, 0.0));
        assert!(!chart.input_key_down(ChartKey::Home, control, false, 0.0));
        assert_eq!(
            chart.active_drawing_tool(),
            Some(DrawingKind::Path),
            "an unbound chord must not touch chart state"
        );
        assert!(chart.drawings().is_empty());
    }

    #[test]
    fn escape_with_nothing_to_cancel_drops_hover_but_is_left_to_the_host() {
        let mut chart = chart();
        let none = InputModifiers::default();
        let (x, y) = series_point(&chart);
        chart.input_pointer_move(at(x, y), false);
        assert!(chart.crosshair.is_some());
        chart.take_input_events();
        chart.input.frame_dirty = false;

        assert!(!chart.input_key_down(ChartKey::Escape, none, false, 0.0));
        assert_eq!(chart.crosshair, None);
        assert_eq!(
            chart.take_input_events(),
            vec![ChartInputEvent::CrosshairLeft]
        );
        assert!(
            chart.input.frame_dirty,
            "the host repaints without the crosshair"
        );
    }

    #[test]
    fn escape_cancels_every_transient_interaction_and_reports_the_crosshair_leaving() {
        let mut chart = chart();
        let none = InputModifiers::default();
        chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None);
        click(&mut chart, 120.0, 120.0);
        click(&mut chart, 300.0, 220.0);
        let id = chart.drawings()[0].id;
        chart.set_selected_drawing(Some(id));
        let (x, y) = series_point(&chart);
        chart.input_pointer_move(at(x, y), false);
        assert_eq!(chart.hovered_series(), Some(0));
        assert!(chart.crosshair.is_some());
        chart.set_drawing_tool(Some(DrawingKind::Rectangle), None, None);
        chart.take_input_events();

        assert!(chart.input_key_down(ChartKey::Escape, none, false, 0.0));
        assert_eq!(chart.active_drawing_tool(), None);
        assert_eq!(chart.selected_drawing(), None);
        assert_eq!(chart.hovered_series(), None);
        assert_eq!(chart.input_hover(), ChartHover::None);
        assert_eq!(chart.crosshair, None);
        assert!(chart.trading_preview().is_none());
        assert_eq!(
            chart.take_input_events(),
            vec![ChartInputEvent::CrosshairLeft]
        );
        assert!(chart.drawing(id).is_some(), "Escape never deletes");
    }

    /// A working buy entry with its stop loss placed on the same price. The entry is listed last,
    /// so snapshot order alone would put the static entry line above the movable stop.
    fn chart_with_stop_on_its_entry() -> (ChartEngine, f64) {
        let mut chart = chart();
        let snapshot: TradingSnapshot = serde_json::from_str(
            r#"{"instrument":{"tick_size":0.25},
                "orders":[
                    {"id":"sl-1","pane_index":0,"price_scale":"right","side":"sell",
                     "kind":"stop","role":"stop_loss","status":"working","price":103.0,
                     "quantity":2.0,"filled_quantity":0.0,"parent_order_id":"entry-1",
                     "revision":1},
                    {"id":"entry-1","pane_index":0,"price_scale":"right","side":"buy",
                     "kind":"limit","role":"working","status":"working","price":103.0,
                     "quantity":2.0,"filled_quantity":0.0,"revision":1}]}"#,
        )
        .unwrap();
        chart.set_trading_snapshot(snapshot).unwrap();
        chart.build_frame();
        let y = chart
            .trading_price_coordinate(0, TradingPriceScale::Right, 103.0)
            .unwrap();
        (chart, y)
    }

    fn hit_order(chart: &ChartEngine, x: f64, y: f64) -> Option<String> {
        chart.trading_hit_at(x, y).and_then(|hit| match hit.object {
            TradingObjectId::Order(id) => Some(id.as_str().to_string()),
            _ => None,
        })
    }

    #[test]
    fn an_armed_drawing_tool_places_on_top_of_an_order_line() {
        let (mut chart, y) = chart_with_stop_on_its_entry();
        assert!(chart.set_drawing_tool(Some(DrawingKind::LongPosition), None, None));
        let x = 200.0;
        chart.input_pointer_move(at(x, y), false);
        assert_eq!(chart.input_cursor(), ChartCursor::Crosshair);
        assert!(
            chart.trading_state.feedback_hover.is_none(),
            "an armed tool shows no order hover it would not honor"
        );
        click(&mut chart, x, y);
        assert!(
            chart
                .take_input_events()
                .iter()
                .any(|event| matches!(event, ChartInputEvent::DrawingCreated(_))),
            "the press over the order line places the position tool"
        );
        assert!(chart.trading_preview().is_none());
        assert!(chart.take_trading_intents().is_empty());
    }

    #[test]
    fn a_selected_position_anchor_on_an_order_line_drags_the_drawing_on_both_axes() {
        let (mut chart, y) = chart_with_stop_on_its_entry();
        assert!(chart.set_drawing_tool(Some(DrawingKind::LongPosition), None, None));
        click(&mut chart, 200.0, y);
        let id = chart.drawings()[0].id;
        chart.set_selected_drawing(Some(id));
        chart.build_frame();
        let before = chart.drawing(id).unwrap().points.clone();
        let (ax, ay) = chart.drawing_point_to_coordinate(id, 0).unwrap();
        assert!(
            hit_order(&chart, ax, ay).is_some(),
            "the entry rests on the order line"
        );

        chart.input_pointer_move(at(ax, ay), false);
        assert_eq!(chart.input_cursor(), ChartCursor::Move);
        assert!(
            chart.trading_state.feedback_hover.is_none(),
            "the handle, not the order line, owns the hover"
        );
        drag(&mut chart, (ax, ay), (ax + 60.0, ay + 40.0));
        let after = chart.drawing(id).unwrap().points.clone();
        assert!(after[0].logical > before[0].logical, "entry moves in time");
        assert!(after[0].price < before[0].price, "entry moves in price");
        assert!(chart.take_trading_intents().is_empty());

        chart.set_selected_drawing(None);
        // Left of the position drawing, so neither the drawing nor the order marker's controls
        // sit under the pointer.
        let bare_x = ax - 100.0;
        assert!(bare_x > 0.0 && bare_x < chart.trading_marker_start());
        chart.input_pointer_move(at(bare_x, y), false);
        assert_eq!(
            chart.input_cursor(),
            ChartCursor::VerticalGrab,
            "away from handles the order line still owns the pointer"
        );
    }

    #[test]
    fn a_stop_on_its_entry_line_is_the_one_the_pointer_hovers_and_drags() {
        let (mut chart, y) = chart_with_stop_on_its_entry();
        let line_x = 200.0;
        let chip_x = chart.trading_marker_start() + 4.0;
        assert_eq!(hit_order(&chart, line_x, y).as_deref(), Some("sl-1"));
        assert_eq!(hit_order(&chart, chip_x, y).as_deref(), Some("sl-1"));

        chart.input_pointer_move(at(chip_x, y), false);
        assert_eq!(chart.input_cursor(), ChartCursor::VerticalGrab);
        let mut regions = Vec::new();
        let mut lines = Vec::new();
        chart.build_trading_frame_for_test(0, 1.0, 1.0, &mut regions, &mut lines);
        let row = y.round() as i32;
        let last_rule = lines
            .iter()
            .rev()
            .find_map(|prim| match prim {
                aeris_charts_render::draw_list::Prim::HLine {
                    y, x0: 0, color, ..
                } if *y == row => Some(*color),
                _ => None,
            })
            .expect("order rules at the shared price");
        assert_eq!(
            last_rule, chart.trading_state.style.stop_loss,
            "the hovered stop paints above its entry"
        );

        drag(&mut chart, (line_x, y), (line_x, y + 40.0));
        let intents = chart.take_trading_intents();
        assert_eq!(intents.len(), 1);
        assert_eq!(intents[0].action, TradingIntentAction::ModifyOrder);
        assert_eq!(
            intents[0].order_id.as_ref().map(OrderId::as_str),
            Some("sl-1")
        );
    }

    #[test]
    fn a_double_click_on_a_trading_order_closes_the_drag_its_second_press_opened() {
        let mut chart = ChartEngine::new(400.0, 240.0, 1.0);
        chart
            .set_series_data(
                0,
                &[10.0, 20.0, 30.0],
                &[99.0, 100.0, 101.0],
                &[102.0, 103.0, 104.0],
                &[98.0, 99.0, 100.0],
                &[101.0, 102.0, 103.0],
            )
            .unwrap();
        chart.time_scale.set_width(400.0);
        let snapshot: TradingSnapshot = serde_json::from_str(
            r#"{"instrument":{"tick_size":0.25},
                "positions":[{"id":"position-1","pane_index":0,"price_scale":"right",
                    "side":"long","average_price":101.0,"quantity":12.0}],
                "orders":[{"id":"tp-1","pane_index":0,"price_scale":"right","side":"sell",
                    "kind":"limit","role":"take_profit","status":"working","price":103.0,
                    "quantity":12.0,"filled_quantity":0.0,"position_id":"position-1",
                    "revision":1}]}"#,
        )
        .unwrap();
        chart.set_trading_snapshot(snapshot).unwrap();
        chart.build_frame();
        let x = chart.trading_marker_start() + 20.0;
        let y = chart
            .trading_price_coordinate(0, TradingPriceScale::Right, 103.0)
            .unwrap();
        // The platform reports the second press of a double-click directly.
        chart.input_pointer_down(at(x, y), 2);
        assert_eq!(
            chart.input.press.map(|press| press.mode),
            Some(PressMode::Trading { dragging: true })
        );
        chart.input_pointer_up(at(x, y));
        assert!(chart.input.press.is_none());
        assert!(
            chart.trading_preview().is_none(),
            "the order drag must not outlive the double-click"
        );
        assert!(chart.take_trading_intents().is_empty());
        chart.input_pointer_move(at(x, y), false);
        assert_ne!(chart.input_cursor(), ChartCursor::VerticalGrabbing);
        assert!(chart.trading_drag_start_at(x, y), "a fresh drag can start");
    }

    #[test]
    fn shift_click_on_a_filled_position_line_starts_a_measure() {
        let mut chart = chart();
        let snapshot: TradingSnapshot = serde_json::from_str(
            r#"{"instrument":{"tick_size":0.25},
                "positions":[{"id":"position-1","pane_index":0,"price_scale":"right",
                    "side":"long","average_price":103.0,"quantity":2.0}]}"#,
        )
        .unwrap();
        chart.set_trading_snapshot(snapshot).unwrap();
        chart.build_frame();
        let y = chart
            .trading_price_coordinate(0, TradingPriceScale::Right, 103.0)
            .unwrap();
        let x = 200.0;
        assert!(
            chart.trading_hit_at(x, y).is_some(),
            "the press is on the line"
        );
        assert!(
            chart.trading_cursor_at(x, y).is_none(),
            "and the line is static"
        );

        chart.input_pointer_down(shifted(x, y), 1);
        chart.input_pointer_up(shifted(x, y));
        assert!(
            chart.measure_active(),
            "Shift measures from the fixed entry"
        );

        assert!(chart.input_key_down(ChartKey::Escape, InputModifiers::default(), false, 0.0));
        let start = chart.scroll_position();
        drag(&mut chart, (x, y), (x + 40.0, y));
        assert_ne!(chart.scroll_position(), start, "a plain drag pans");
        assert!(chart.take_trading_intents().is_empty());
    }

    #[test]
    fn a_double_click_closes_measure_and_pan_sessions() {
        let mut chart = chart();
        let (x, y) = empty_pane_point(&chart);
        chart.input_pointer_down(shifted(x, y), 1);
        chart.input_pointer_up(shifted(x, y));
        assert!(chart.measure_active());
        chart.input_pointer_down(shifted(x, y), 2);
        chart.input_pointer_up(shifted(x, y));
        assert!(chart.input.press.is_none());

        let start = chart.scroll_position();
        chart.input_pointer_down(at(x, y), 1);
        chart.input_pointer_up(at(x, y));
        chart.input_pointer_down(at(x, y), 2);
        chart.input_pointer_up(at(x, y));
        drag(&mut chart, (x, y), (x + 40.0, y));
        assert_ne!(
            chart.scroll_position(),
            start,
            "the next pan starts from a closed session"
        );
    }

    fn area_chart_with_delta_tooltip() -> (ChartEngine, NativePrimitiveId) {
        let mut chart = chart();
        chart.series[0].kind = SeriesKind::Area;
        let primitive = chart
            .add_delta_tooltip(0, DeltaTooltipOptions::default())
            .unwrap();
        (chart, primitive)
    }

    #[test]
    fn two_touches_commit_a_delta_tooltip_range_inside_the_controller() {
        let (mut chart, primitive) = area_chart_with_delta_tooltip();
        let (_, y) = empty_pane_point(&chart);
        let touch = |id, x, timestamp_ms| PointerInput {
            id,
            device: InputDevice::Touch,
            x,
            y,
            timestamp_ms,
            ..PointerInput::default()
        };
        let x10 = chart.time_scale.index_to_coordinate(10);
        let x40 = chart.time_scale.index_to_coordinate(40);
        chart.input_pointer_down(touch(1, x10, 10.0), 1);
        chart.input_pointer_down(touch(2, x40, 20.0), 1);
        assert_eq!(chart.delta_tooltip_active_range(primitive), None);
        chart.take_input_events();
        chart.input_pointer_move(touch(2, x40, 30.0), true);
        assert!(
            chart.delta_tooltip_active_range(primitive).is_some(),
            "two touches commit a comparison without a host bridge"
        );
        assert_eq!(
            chart.take_input_events(),
            vec![ChartInputEvent::DeltaTooltipChanged]
        );
        chart.input_pointer_up(touch(2, x40, 40.0));
        chart.input_pointer_up(touch(1, x10, 50.0));
        assert!(chart.delta_tooltip_active_range(primitive).is_some());
    }

    #[test]
    fn mouse_delta_tooltip_changes_queue_one_notice_per_drain() {
        let (mut chart, primitive) = area_chart_with_delta_tooltip();
        let (_, y) = empty_pane_point(&chart);
        let x10 = chart.time_scale.index_to_coordinate(10);
        let x40 = chart.time_scale.index_to_coordinate(40);
        chart.input_pointer_down(at(x10, y), 1);
        chart.input_pointer_move(at(x10 + 20.0, y), true);
        chart.input_pointer_move(at(x40, y), true);
        chart.input_pointer_up(at(x40, y));
        assert!(chart.delta_tooltip_active_range(primitive).is_some());
        let events = chart.take_input_events();
        assert_eq!(
            events
                .iter()
                .filter(|event| **event == ChartInputEvent::DeltaTooltipChanged)
                .count(),
            1,
            "{events:?}"
        );
    }

    #[test]
    fn hover_arbitration_ranks_host_primitives_against_drawings_and_series() {
        let mut chart = chart();
        let (x, y) = series_point(&chart);
        chart.input_pointer_move(at(x, y), false);
        assert_eq!(chart.input_hover(), ChartHover::Series(0));
        let hit = |series, layer| HostPrimitiveHit {
            series,
            layer,
            cursor: false,
        };
        let top = hit(None, HostPrimitiveLayer::Top);
        assert_eq!(
            chart.resolve_pointer_hover(x, y, Some(top)),
            ChartHover::HostPrimitive(top)
        );
        assert_eq!(chart.hovered_series(), None);
        let own = hit(Some(0), HostPrimitiveLayer::Normal);
        assert_eq!(
            chart.resolve_pointer_hover(x, y, Some(own)),
            ChartHover::HostPrimitive(own),
            "a series' normal primitive blocks its own built-in hit"
        );
        assert_eq!(chart.hovered_series(), Some(0));
        let bottom = hit(None, HostPrimitiveLayer::Bottom);
        assert_eq!(
            chart.resolve_pointer_hover(x, y, Some(bottom)),
            ChartHover::Series(0),
            "a bottom primitive survives only without a series hit"
        );
        let (ex, ey) = empty_pane_point(&chart);
        chart.input_pointer_move(at(ex, ey), false);
        assert_eq!(chart.input_hover(), ChartHover::None);
        assert_eq!(
            chart.resolve_pointer_hover(ex, ey, Some(bottom)),
            ChartHover::HostPrimitive(bottom)
        );
        chart.clear_hover();
        assert_eq!(chart.input_hover(), ChartHover::None);
    }

    #[test]
    fn focused_axis_and_separator_targets_own_their_key_bindings() {
        let mut chart = chart();
        chart.add_pane(true).unwrap();
        relayout(&mut chart);
        let none = InputModifiers::default();
        let price = ChartFocusTarget::PriceAxis {
            pane: 0,
            target: PriceScaleTarget::Right,
        };
        chart.set_price_scale_visible_range_for(0, PriceScaleTarget::Right, 90.0, 110.0);
        assert!(chart.input_target_key_down(price, ChartKey::ArrowUp, none));
        let (from, to) = chart
            .price_scale_visible_range_for(0, PriceScaleTarget::Right)
            .unwrap();
        assert!((to - from - 19.0).abs() < 1e-9, "{from}..{to}");
        assert!(((from + to) / 2.0 - 100.0).abs() < 1e-9);
        assert!(chart.input_target_key_down(price, ChartKey::ArrowDown, none));
        let (from, to) = chart
            .price_scale_visible_range_for(0, PriceScaleTarget::Right)
            .unwrap();
        assert!((to - from - 19.0 * 1.05).abs() < 1e-9);
        assert!(chart.input_target_key_down(price, ChartKey::Home, none));
        assert_eq!(
            chart.price_scale_auto_scale_for(0, PriceScaleTarget::Right),
            Some(true)
        );
        assert!(!chart.input_target_key_down(price, ChartKey::PageUp, none));

        let start = chart.scroll_position();
        assert!(chart.input_target_key_down(ChartFocusTarget::TimeAxis, ChartKey::ArrowLeft, none));
        assert_eq!(chart.scroll_position(), start - 1.0);
        assert!(!chart.input_animating(), "a focused step is discrete");
        chart.set_bar_spacing(20.0);
        assert!(chart.input_target_key_down(ChartFocusTarget::TimeAxis, ChartKey::Home, none));
        assert_eq!(chart.bar_spacing(), 6.0);

        let separator = ChartFocusTarget::Separator(0);
        let height = chart.panes[0].height;
        assert!(chart.input_target_key_down(separator, ChartKey::ArrowUp, none));
        assert_eq!(chart.input.take_frame_invalidation(), (true, true));
        relayout(&mut chart);
        assert!((chart.panes[0].height - (height - 10.0)).abs() < 1.0);
        assert!(chart.input_target_key_down(separator, ChartKey::Home, none));
        relayout(&mut chart);
        assert!((chart.panes[0].height - chart.panes[1].height).abs() < 1.0);
        assert!(!chart.input_target_key_down(ChartFocusTarget::Separator(1), ChartKey::Home, none));
    }

    #[test]
    fn focused_drawing_edits_commit_atomically_or_cancel_to_their_start() {
        let mut chart = chart();
        let none = InputModifiers::default();
        chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None);
        click(&mut chart, 120.0, 120.0);
        click(&mut chart, 300.0, 220.0);
        let id = chart.drawings()[0].id;
        let target = ChartFocusTarget::Drawing(id);
        let original = chart.drawing(id).unwrap().points.clone();

        assert!(
            !chart.input_target_key_down(target, ChartKey::ArrowRight, none),
            "arrows nudge only inside an edit"
        );
        assert_eq!(
            chart.selected_drawing(),
            Some(id),
            "focus selects the drawing"
        );
        assert!(chart.input_target_key_down(target, ChartKey::Enter, none));
        assert_eq!(chart.drawing_edit_session(), Some((id, None)));
        assert!(chart.input_target_key_down(target, ChartKey::ArrowRight, none));
        assert!(chart.input_target_key_down(target, ChartKey::ArrowDown, none));
        assert_ne!(chart.drawing(id).unwrap().points, original);
        assert!(chart.input_target_key_down(target, ChartKey::Escape, none));
        assert_eq!(chart.drawing_edit_session(), None);
        assert_eq!(chart.drawing(id).unwrap().points, original);

        assert!(chart.input_target_key_down(target, ChartKey::Enter, none));
        assert!(chart.input_target_key_down(target, ChartKey::Tab, none));
        assert_eq!(chart.drawing_edit_session(), Some((id, Some(0))));
        let shift = InputModifiers {
            shift: true,
            ..InputModifiers::default()
        };
        assert!(chart.input_target_key_down(target, ChartKey::Tab, shift));
        assert_eq!(chart.drawing_edit_session(), Some((id, Some(1))));
        assert!(chart.input_target_key_down(target, ChartKey::Tab, none));
        assert!(chart.input_target_key_down(target, ChartKey::ArrowRight, shift));
        assert!(chart.input_target_key_down(target, ChartKey::ArrowRight, shift));
        let edited = chart.drawing(id).unwrap().points.clone();
        assert_eq!(edited[1], original[1], "only the focused anchor moves");
        assert_ne!(edited[0], original[0]);
        assert!(chart.input_target_key_down(target, ChartKey::Enter, none));
        assert_eq!(chart.drawing_edit_session(), None);
        assert!(chart.undo());
        assert_eq!(
            chart.drawing(id).unwrap().points,
            original,
            "one undo reverts the whole committed edit"
        );

        assert!(chart.input_target_key_down(target, ChartKey::Delete, none));
        assert!(chart.drawing(id).is_none());
        assert!(!chart.input_target_key_down(target, ChartKey::Enter, none));
    }

    #[test]
    fn keyboard_sequence_backspace_and_enter_share_drawing_creation() {
        let mut chart = chart();
        let none = InputModifiers::default();
        assert!(chart.set_drawing_tool(Some(DrawingKind::Path), None, None));
        chart.drawing_tool_activate(120.0, 120.0, DrawingModifiers::default());
        chart.drawing_tool_activate(200.0, 160.0, DrawingModifiers::default());
        assert!(chart.drawing_create_active());
        assert!(chart.input_key_down(ChartKey::Backspace, none, false, 0.0));
        assert!(chart.drawing_create_active());
        chart.drawing_tool_activate(240.0, 200.0, DrawingModifiers::default());
        assert!(chart.input_key_down(ChartKey::Enter, none, false, 0.0));
        let [ChartInputEvent::DrawingCreated(id)] = chart.take_input_events()[..] else {
            panic!("Enter must report the committed path");
        };
        assert!(chart.drawing(id).is_some());
    }

    #[test]
    fn keyboard_delete_requests_host_owned_series_removal() {
        let mut chart = chart();
        chart.set_selected_series(Some(0));
        assert!(chart.input_key_down(ChartKey::Delete, InputModifiers::default(), false, 0.0));
        assert_eq!(
            chart.take_input_events(),
            vec![ChartInputEvent::RemoveSeries(0)]
        );
    }

    #[test]
    fn keyboard_delete_of_an_indicator_output_reports_its_binding() {
        let mut chart = chart();
        let outputs = chart.add_indicator_kind(
            0,
            IndicatorKind::Bollinger {
                period: 20,
                deviation: 2.0,
            },
            None,
        );
        let [binding, _, lower] = outputs[..] else {
            panic!("Bollinger bands publish three outputs");
        };
        chart.take_input_events();
        chart.set_selected_series(Some(lower));
        assert!(chart.input_key_down(ChartKey::Delete, InputModifiers::default(), false, 0.0));
        assert!(!chart.has_indicator_bindings());
        assert_eq!(chart.selected_series(), None);
        assert_eq!(
            chart.take_input_events(),
            vec![ChartInputEvent::IndicatorRemoved(binding)],
            "a host tracking the binding learns it is gone, and is not asked to remove a series"
        );
    }

    #[test]
    fn keyboard_undo_and_redo_share_the_drawing_history() {
        let mut chart = chart();
        let control = InputModifiers {
            control: true,
            ..InputModifiers::default()
        };
        let control_shift = InputModifiers {
            shift: true,
            ..control
        };
        assert!(chart.set_drawing_tool(Some(DrawingKind::Rectangle), None, None));
        click(&mut chart, 120.0, 120.0);
        click(&mut chart, 300.0, 220.0);
        let id = chart.drawings()[0].id;
        assert!(chart.input_key_down(ChartKey::Undo, control, false, 0.0));
        assert!(chart.drawing(id).is_none());
        assert!(chart.input_key_down(ChartKey::Redo, control_shift, false, 0.0));
        assert!(chart.drawing(id).is_some());
    }

    #[test]
    fn reduced_motion_uses_discrete_arrow_steps_without_animation() {
        let mut chart = chart();
        let mut options = chart.interaction_options();
        options.reduced_motion = true;
        chart.set_interaction_options(options);
        let start = chart.scroll_position();
        assert!(chart.input_key_down(ChartKey::ArrowRight, InputModifiers::default(), false, 0.0));
        assert_eq!(chart.scroll_position(), start + 1.0);
        assert!(!chart.input_animating());
        assert!(chart.input_key_down(ChartKey::ArrowRight, InputModifiers::default(), true, 25.0));
        assert_eq!(chart.scroll_position(), start + 2.0);
        assert!(!chart.input_animating());
    }

    #[test]
    fn wheel_routing_follows_interaction_options() {
        let mut chart = chart();
        let wheel = |x, y, delta_y| WheelSample {
            x,
            y,
            delta_y,
            ..WheelSample::default()
        };
        let spacing = chart.bar_spacing();
        assert!(chart.input_wheel(wheel(300.0, 100.0, 1.0)));
        assert_ne!(chart.bar_spacing(), spacing);

        let axis_x = chart.pane_w + 10.0;
        let range = chart.price_scale_visible_range_for(0, PriceScaleTarget::Right);
        let spacing = chart.bar_spacing();
        assert!(chart.input_wheel(wheel(axis_x, 100.0, 1.0)));
        assert_ne!(
            chart.bar_spacing(),
            spacing,
            "auto mode zooms time everywhere"
        );
        assert_eq!(
            chart.price_scale_visible_range_for(0, PriceScaleTarget::Right),
            range
        );

        chart.set_interaction_options(InteractionOptions {
            price_axis_wheel_zoom: true,
            ..InteractionOptions::default()
        });
        assert!(chart.input_wheel(wheel(axis_x, 100.0, 1.0)));
        assert_ne!(
            chart.price_scale_visible_range_for(0, PriceScaleTarget::Right),
            range
        );

        chart.set_interaction_options(InteractionOptions {
            wheel_zoom: false,
            ..InteractionOptions::default()
        });
        assert!(!chart.input_wheel(wheel(300.0, 100.0, 1.0)));
        let spacing = chart.bar_spacing();
        assert!(chart.input_pinch(300.0, 100.0, 0.1, 0.0));
        assert_ne!(chart.bar_spacing(), spacing);
        chart.set_interaction_options(InteractionOptions {
            wheel_zoom: false,
            pinch_zoom: false,
            ..InteractionOptions::default()
        });
        assert!(!chart.input_pinch(300.0, 100.0, 0.1, 0.0));
    }

    #[test]
    fn consumed_wheel_promotes_its_position_to_the_input_cursor() {
        let mut chart = chart();
        chart.input_pointer_move(at(300.0, 100.0), false);
        let axis_x = chart.pane_w + 10.0;
        assert!(chart.input_wheel(WheelSample {
            x: axis_x,
            y: 100.0,
            delta_y: 1.0,
            ..WheelSample::default()
        }));
        assert_eq!(chart.input_cursor(), ChartCursor::ResizeVertical);
    }

    #[test]
    fn touch_pinch_keeps_membership_and_rebases_the_primary_finger() {
        let mut chart = chart();
        let (x, y) = empty_pane_point(&chart);
        let touch = |id, x, timestamp_ms| PointerInput {
            id,
            device: InputDevice::Touch,
            x,
            y,
            timestamp_ms,
            ..PointerInput::default()
        };
        let spacing = chart.bar_spacing();
        chart.input_pointer_down(touch(1, x, 10.0), 1);
        chart.input_pointer_down(touch(2, x + 60.0, 20.0), 1);
        chart.input_pointer_down(touch(3, x + 120.0, 25.0), 1);
        chart.input_cancel_pointer(3);
        chart.input_pointer_move(touch(2, x + 90.0, 30.0), true);
        assert!(
            chart.bar_spacing() > spacing,
            "two touch members zoom together"
        );
        chart.input_pointer_up(touch(2, x + 90.0, 40.0));
        let position = chart.scroll_position();
        chart.input_pointer_move(touch(1, x + 20.0, 50.0), true);
        chart.input_pointer_move(touch(1, x + 40.0, 60.0), true);
        assert_ne!(
            chart.scroll_position(),
            position,
            "primary touch continues as a pan"
        );
        chart.input_pointer_up(touch(1, x + 40.0, 70.0));
        assert!(
            chart.take_input_events().is_empty(),
            "pinch release is never a click"
        );
    }

    #[test]
    fn touch_long_press_tracks_crosshair_and_exits_on_the_next_tap() {
        let mut chart = chart();
        let (x, y) = empty_pane_point(&chart);
        let touch = |id, x, timestamp_ms| PointerInput {
            id,
            device: InputDevice::Touch,
            x,
            y,
            timestamp_ms,
            ..PointerInput::default()
        };
        chart.input_pointer_down(touch(1, x, 100.0), 1);
        assert!(chart.input_touch_page_scroll_candidate(1));
        assert_eq!(chart.crosshair, None, "a held finger has no crosshair yet");
        assert_eq!(chart.input_wake_deadline_ms(), Some(500.0));
        assert!(!chart.input_tick(499.0));
        assert_eq!(chart.crosshair, None);
        assert!(chart.input_tick(500.0));
        assert_eq!(chart.crosshair, Some((x, y)));
        assert!(!chart.input_touch_page_scroll_candidate(1));
        let scroll = chart.scroll_position();
        chart.input_pointer_move(touch(1, x + 20.0, 510.0), true);
        assert_eq!(chart.scroll_position(), scroll);
        assert_eq!(chart.crosshair, Some((x + 20.0, y)));
        chart.input_pointer_up(touch(1, x + 20.0, 520.0));
        assert_eq!(
            chart.crosshair,
            Some((x + 20.0, y)),
            "the crosshair stays after lifting"
        );
        assert!(chart.take_input_events().is_empty());
        // A later drag moves the kept crosshair by the finger's travel, without panning.
        chart.input_pointer_down(touch(2, x + 100.0, 600.0), 1);
        chart.input_pointer_move(touch(2, x + 90.0, 610.0), true);
        assert_eq!(chart.crosshair, Some((x + 10.0, y)));
        assert_eq!(chart.scroll_position(), scroll);
        chart.input_pointer_up(touch(2, x + 90.0, 620.0));
        assert_eq!(chart.crosshair, Some((x + 10.0, y)));
        chart.input_pointer_down(touch(3, x + 30.0, 700.0), 1);
        chart.input_pointer_up(touch(3, x + 30.0, 710.0));
        assert_eq!(chart.crosshair, None);
        assert!(chart.take_input_events().is_empty());
    }

    #[test]
    fn touch_taps_pans_and_pinches_never_show_the_crosshair() {
        let mut chart = chart();
        let (x, y) = empty_pane_point(&chart);
        let touch = |id, x, timestamp_ms| PointerInput {
            id,
            device: InputDevice::Touch,
            x,
            y,
            timestamp_ms,
            ..PointerInput::default()
        };
        let scroll = chart.scroll_position();
        chart.input_pointer_down(touch(1, x, 100.0), 1);
        assert_eq!(chart.crosshair, None);
        chart.input_pointer_move(touch(1, x + 40.0, 150.0), true);
        chart.input_pointer_move(touch(1, x + 80.0, 200.0), true);
        assert_ne!(chart.scroll_position(), scroll, "the finger pans");
        assert_eq!(chart.crosshair, None, "a pan shows no crosshair");
        chart.input_pointer_up(touch(1, x + 80.0, 210.0));
        assert_eq!(chart.crosshair, None);

        chart.input_pointer_down(touch(2, x, 1_000.0), 1);
        chart.input_pointer_up(touch(2, x, 1_050.0));
        assert_eq!(chart.crosshair, None, "a tap shows no crosshair");
        assert!(
            chart
                .take_input_events()
                .iter()
                .any(|event| matches!(event, ChartInputEvent::Click { .. })),
            "the tap is still a click"
        );

        chart.input_pointer_down(touch(3, x, 2_000.0), 1);
        chart.input_pointer_down(touch(4, x + 60.0, 2_010.0), 1);
        chart.input_pointer_up(touch(4, x + 60.0, 2_020.0));
        chart.input_pointer_move(touch(3, x + 30.0, 2_030.0), true);
        assert_eq!(
            chart.crosshair, None,
            "the finger left after a pinch only pans"
        );
        chart.input_pointer_up(touch(3, x + 30.0, 2_040.0));
        assert_eq!(chart.crosshair, None);
    }

    #[test]
    fn touch_drawing_paints_an_accent_reticle_and_mouse_drawing_does_not() {
        let primary = Color::parse_css(aeris_charts_core::style::LIGHT_PRIMARY_CSS).unwrap();
        let reticle = |chart: &mut ChartEngine| {
            let frame = chart.build_frame();
            let main = &frame.panes[0].main;
            let lines = main
                .iter()
                .filter(|primitive| {
                    matches!(primitive, Prim::VLine { color, .. } | Prim::HLine { color, .. }
                        if *color == primary)
                })
                .count();
            let dot = main.iter().any(
                |primitive| matches!(primitive, Prim::Circle { fill, .. } if *fill == primary),
            );
            (lines, dot)
        };
        let mut chart = chart();
        let (x, y) = empty_pane_point(&chart);
        chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None);
        chart.input_pointer_move(at(x, y), false);
        assert!(chart.crosshair.is_some());
        assert_eq!(
            reticle(&mut chart),
            (0, false),
            "the mouse keeps the plain crosshair"
        );

        let touch = |timestamp_ms| PointerInput {
            id: 9,
            device: InputDevice::Touch,
            x,
            y,
            timestamp_ms,
            ..PointerInput::default()
        };
        chart.input_pointer_down(touch(100.0), 1);
        assert_eq!(
            reticle(&mut chart),
            (2, true),
            "touch placement paints accent lines and the center dot"
        );
        chart.input_pointer_up(touch(110.0));
        chart.input_pointer_move(at(x + 20.0, y), false);
        assert_eq!(reticle(&mut chart), (0, false));
    }

    #[test]
    fn touch_tracking_exit_on_end_and_drag_cancellation_use_engine_policy() {
        let mut chart = chart();
        let (x, y) = empty_pane_point(&chart);
        chart.set_interaction_options(InteractionOptions {
            touch_tracking_exit_on_end: true,
            ..chart.interaction_options()
        });
        let touch = |x, timestamp_ms| PointerInput {
            id: 7,
            device: InputDevice::Touch,
            x,
            y,
            timestamp_ms,
            ..PointerInput::default()
        };
        chart.input_pointer_down(touch(x, 100.0), 1);
        chart.input_pointer_move(touch(x + 8.0, 120.0), true);
        assert_eq!(chart.input_wake_deadline_ms(), None);
        assert!(!chart.input_tick(500.0));
        chart.input_pointer_up(touch(x + 8.0, 510.0));
        chart.input_pointer_down(touch(x, 600.0), 1);
        assert!(chart.input_tick(1000.0));
        chart.input_pointer_up(touch(x, 1010.0));
        assert_eq!(chart.crosshair, None);
    }

    #[test]
    fn wheel_zoom_pins_the_right_edge_while_modifiers_and_pinch_zoom_at_the_pointer() {
        let mut chart = chart();
        let cursor = 300.0;
        let wheel = |delta_y, modifiers| WheelSample {
            x: cursor,
            y: 100.0,
            delta_y,
            modifiers,
            ..WheelSample::default()
        };
        // Plain wheel: exact 10% steps with the right offset in bars (the gap after the latest bar)
        // unchanged, wherever the pointer is.
        let spacing = chart.bar_spacing();
        let offset = chart.time_scale.right_offset();
        assert!(chart.input_wheel(wheel(-1.0, InputModifiers::default())));
        assert!((chart.bar_spacing() - spacing * 0.9).abs() < 1e-9);
        assert_eq!(chart.time_scale.right_offset(), offset);

        // A coalesced fast spin moves exactly one notch.
        let mut stepped = self::chart();
        assert!(stepped.input_wheel(wheel(1.0, InputModifiers::default())));
        let mut coalesced = self::chart();
        assert!(coalesced.input_wheel(wheel(3.0, InputModifiers::default())));
        assert!((coalesced.bar_spacing() - stepped.bar_spacing()).abs() < 1e-9);
        assert!((coalesced.bar_spacing() - spacing * 1.1).abs() < 1e-9);

        // Horizontal wheel pan moves 80 px per normalized wheel notch.
        let mut panned = self::chart();
        let before = panned.time_scale.right_offset();
        assert!(panned.input_wheel(WheelSample {
            x: cursor,
            y: 100.0,
            delta_x: -0.5,
            ..WheelSample::default()
        }));
        let moved_px = (panned.time_scale.right_offset() - before) * panned.bar_spacing();
        assert!(
            (moved_px + 40.0).abs() < 1e-9,
            "wheel pan moved {moved_px} px"
        );

        // Ctrl (and macOS Cmd) wheel and pinch keep the point under the pointer fixed.
        for modifiers in [
            InputModifiers {
                control: true,
                ..InputModifiers::default()
            },
            InputModifiers {
                meta: true,
                ..InputModifiers::default()
            },
        ] {
            let before = chart.time_scale.coordinate_to_float_index(cursor);
            assert!(chart.input_wheel(wheel(1.0, modifiers)));
            let after = chart.time_scale.coordinate_to_float_index(cursor);
            assert!(
                (before - after).abs() < 1e-6,
                "{modifiers:?}: {before} -> {after}"
            );
        }
        let before = chart.time_scale.coordinate_to_float_index(cursor);
        assert!(chart.input_pinch(cursor, 100.0, 0.1, 0.0));
        let after = chart.time_scale.coordinate_to_float_index(cursor);
        assert!((before - after).abs() < 1e-6, "pinch: {before} -> {after}");

        chart.set_interaction_options(InteractionOptions {
            wheel_zoom: false,
            pinch_zoom: false,
            ..InteractionOptions::default()
        });
        assert!(!chart.input_pinch(cursor, 100.0, 0.1, 0.0));
    }

    #[test]
    fn context_menu_reports_region_and_pane_context() {
        let mut chart = chart();
        let (x, y) = series_point(&chart);
        chart.input_context_menu(x, y);
        let axis_x = chart.pane_w + 10.0;
        chart.input_context_menu(axis_x, 100.0);
        let events = chart.take_input_events();
        let [
            ChartInputEvent::ContextMenu(pane),
            ChartInputEvent::ContextMenu(axis),
        ] = events[..]
        else {
            panic!("two context menus: {events:?}");
        };
        assert_eq!(pane.region, ChartRegion::Pane);
        assert_eq!(pane.context.and_then(|context| context.series), Some(0));
        assert!(matches!(
            axis.region,
            ChartRegion::PriceAxis { pane: 0, .. }
        ));
        assert_eq!(axis.context, None);
    }

    #[test]
    fn brushable_area_styles_its_range_and_escape_clears_it() {
        let mut chart = chart();
        chart.series[0].kind = SeriesKind::Area;
        assert!(chart.set_brushable_area(
            0,
            Some(DeltaTooltipOptions {
                requires_shift_drag: true,
                ..DeltaTooltipOptions::default()
            })
        ));
        let (x, y) = empty_pane_point(&chart);
        let start = chart.scroll_position();
        chart.input_pointer_down(shifted(x, y), 1);
        chart.input_pointer_move(shifted(x + 80.0, y), true);
        chart.input_pointer_up(shifted(x + 80.0, y));
        assert_eq!(chart.scroll_position(), start, "the brush owns the drag");
        assert!(chart.series_entry(0).unwrap().area_brush.is_some());

        chart.input_pointer_down(at(x, y), 2);
        chart.input_pointer_up(at(x, y));
        assert!(chart.series_entry(0).unwrap().area_brush.is_none());

        chart.input_pointer_down(shifted(x, y), 1);
        chart.input_pointer_move(shifted(x + 80.0, y), true);
        chart.input_pointer_up(shifted(x + 80.0, y));
        assert!(chart.series_entry(0).unwrap().area_brush.is_some());

        let none = InputModifiers::default();
        assert!(chart.input_key_down(ChartKey::Escape, none, false, 0.0));
        assert!(chart.series_entry(0).unwrap().area_brush.is_none());
        assert!(chart.set_brushable_area(0, None));
        assert!(!chart.is_brushable_area(0));
    }

    #[test]
    fn brushable_area_applies_explicit_styles_inside_engine() {
        let mut chart = chart();
        chart.series[0].kind = SeriesKind::Area;
        let red = Color::rgba(210, 30, 40, 255);
        let blue = Color::rgba(20, 60, 220, 255);
        let green = Color::rgba(20, 180, 70, 255);
        assert!(chart.set_brushable_area_with_styles(
            0,
            Some(DeltaTooltipOptions::default()),
            AreaBrushOverrides {
                outside: BrushStyleOverride {
                    line_color: Some(red),
                    line_width: Some(3.5),
                    ..Default::default()
                },
                positive: BrushStyleOverride {
                    line_color: Some(blue),
                    top_color: Some(green),
                    ..Default::default()
                },
                negative: BrushStyleOverride {
                    line_color: Some(green),
                    ..Default::default()
                },
            },
        ));
        let (x, y) = empty_pane_point(&chart);
        chart.input_pointer_down(shifted(x, y), 1);
        chart.input_pointer_move(shifted(x + 80.0, y), true);
        chart.input_pointer_up(shifted(x + 80.0, y));
        let brush = chart.series_entry(0).unwrap().area_brush.as_ref().unwrap();
        assert_eq!(brush.outside.line_color, red);
        assert_eq!(brush.outside.line_width, 3.5);
        if chart.brushable_area_range(0).unwrap().positive {
            assert_eq!(brush.ranges[0].style.line_color, blue);
            assert_eq!(brush.ranges[0].style.top_color, green);
        } else {
            assert_eq!(brush.ranges[0].style.line_color, green);
        }
    }

    #[test]
    fn frame_preparation_rebuilds_after_any_input_or_invalidation_and_only_then() {
        let mut chart = chart();
        let mut frame = ChartFrame::default();
        let mut axis = Vec::new();
        let mut prepare = |chart: &mut ChartEngine| {
            chart
                .prepare_financial_frame_with_measure(
                    FinancialFrameRequest {
                        width: 800.0,
                        height: 500.0,
                        dpr: 1.0,
                        force_layout: false,
                        allow_axis_shrink: false,
                        force_frame: false,
                        force_axis: false,
                        layout_only: false,
                        fit_content: false,
                        frame: &mut frame,
                        axis_frame: None,
                        axis_primitives: Some(&mut axis),
                    },
                    |_, _| 48.0,
                    |_, _| 48.0,
                )
                .frame_built
        };
        assert!(prepare(&mut chart));
        assert!(!prepare(&mut chart), "an unchanged chart reuses its frame");

        let (x, y) = series_point(&chart);
        chart.input_pointer_move(at(x, y), false);
        assert!(chart.frame_pending());
        assert!(prepare(&mut chart), "pointer hover rebuilds");
        assert!(!chart.frame_pending());
        assert!(!prepare(&mut chart));
        chart.input_pointer_move(at(x, y), false);
        assert!(
            !chart.frame_pending(),
            "an identical hover sample changes nothing"
        );
        assert!(!prepare(&mut chart));

        chart.set_hovered_series(None);
        assert!(prepare(&mut chart), "an overlay-only invalidation rebuilds");
        assert!(!prepare(&mut chart));
    }

    #[test]
    fn interaction_defaults_match_the_browser_host() {
        let options = InteractionOptions::default();
        assert!(options.pan && options.wheel_scroll && options.wheel_zoom && options.pinch_zoom);
        assert_eq!(options.wheel_behavior, WheelBehavior::Auto);
        assert!(options.axis_double_click_reset_time && options.axis_double_click_reset_price);
        assert!(options.axis_scale_price && options.axis_scale_time && options.panes_resize);
        assert!(!options.kinetic_mouse && !options.price_axis_wheel_zoom);
    }

    /// A host that only builds frames (the browser main thread) still gets one knot per frame:
    /// frame construction applies the coalesced sample, so the brush draws live and commits
    /// its full stroke instead of a start-to-release line.
    #[test]
    fn frame_construction_applies_captured_freehand_samples() {
        let mut chart = chart();
        chart.set_drawing_tool(Some(DrawingKind::Brush), None, None);
        chart.input_pointer_down(at(100.0, 100.0), 1);
        for step in 1..=5 {
            let t = f64::from(step);
            chart.input_pointer_move(at(100.0 + 20.0 * t, 100.0 + 15.0 * (t * 1.3).sin()), true);
            assert!(chart.frame_pending());
            chart.build_frame();
            assert!(
                chart.input.pending_capture.is_none(),
                "the sample was consumed by the frame"
            );
        }
        chart.input_pointer_up(at(200.0, 100.0 + 15.0 * 6.5_f64.sin()));
        let events = chart.take_input_events();
        let [ChartInputEvent::DrawingCreated(id)] = events[..] else {
            panic!("the brush commits: {events:?}");
        };
        assert_eq!(chart.drawing(id).unwrap().points.len(), 6);
    }

    /// Native platforms may deliver motion per HID report (Wayland: often one axis per event). A
    /// captured freehand stream forwards only the newest sample per frame, so device cadence never
    /// becomes stroke knots.
    #[test]
    fn captured_freehand_motion_coalesces_to_one_knot_per_frame() {
        let mut chart = chart();
        chart.set_drawing_tool(Some(DrawingKind::Brush), None, None);
        chart.input_pointer_down(at(100.0, 100.0), 1);
        for (x, y) in [
            (101.5, 100.0),
            (101.5, 101.5),
            (103.0, 101.5),
            (103.0, 103.0),
        ] {
            chart.input_pointer_move(at(x, y), true);
        }
        assert!(
            chart.flush_coalesced_input(),
            "the newest sample becomes a knot"
        );
        assert!(
            !chart.flush_coalesced_input(),
            "an idle frame captures nothing"
        );
        chart.input_pointer_up(at(103.0, 103.0));
        let events = chart.take_input_events();
        let [ChartInputEvent::DrawingCreated(id)] = events[..] else {
            panic!("the brush commits: {events:?}");
        };
        assert_eq!(chart.drawing(id).unwrap().points.len(), 2);
    }

    #[test]
    fn a_click_after_a_pan_keeps_its_position_and_the_next_pan_starts_there() {
        let mut chart = chart();
        let (x, y) = empty_pane_point(&chart);
        let initial = chart.scroll_position();
        drag(&mut chart, (x, y), (x + 40.0, y));
        let after_pan = chart.scroll_position();
        let first_delta = after_pan - initial;
        assert!(first_delta != 0.0);
        click(&mut chart, x, y);
        assert_eq!(chart.scroll_position(), after_pan);
        drag(&mut chart, (x, y), (x + 40.0, y));
        assert!((chart.scroll_position() - (after_pan + first_delta)).abs() < 1e-9);
    }

    #[test]
    fn leaving_clears_hover_but_keeps_a_captured_drag() {
        let mut chart = chart();
        let (x, y) = series_point(&chart);
        chart.input_pointer_move(at(x, y), false);
        assert!(chart.crosshair.is_some());
        assert_eq!(chart.hovered_series(), Some(0));
        chart.input_pointer_leave();
        assert_eq!(chart.crosshair, None);
        assert_eq!(chart.hovered_series(), None);

        chart.input_pointer_down(at(x, y), 1);
        chart.input_pointer_move(at(x + 40.0, y), true);
        chart.input_pointer_leave();
        assert_eq!(chart.input_cursor(), ChartCursor::Grabbing);
        chart.input_pointer_up(at(x + 40.0, y));
    }

    #[test]
    fn text_annotation_creation_and_reedit_use_the_engine_controller() {
        let mut chart = chart();
        assert!(chart.set_drawing_tool(Some(DrawingKind::Note), None, None));
        // The pinned point, then the box (hanging from the second click).
        click(&mut chart, 250.0, 180.0);
        assert!(chart.take_input_events().is_empty());
        click(&mut chart, 300.0, 200.0);
        let events = chart.take_input_events();
        let [ChartInputEvent::DrawingCreated(id)] = events[..] else {
            panic!("note creation must notify the host: {events:?}");
        };
        assert_eq!(chart.drawing_text_edit().map(|session| session.0), Some(id));
        assert!(chart.set_drawing_text_edit("Remember", 8));
        assert!(chart.commit_drawing_text_edit());
        assert_eq!(chart.drawing(id).unwrap().text, "Remember");
        // A click inside the box reopens the editor.
        click(&mut chart, 300.0, 212.0);
        assert_eq!(chart.drawing_text_edit().map(|session| session.0), Some(id));
        assert!(chart.cancel_drawing_text_edit());

        assert!(chart.set_drawing_tool(Some(DrawingKind::Callout), None, None));
        click(&mut chart, 300.0, 200.0);
        assert!(
            !chart
                .take_input_events()
                .iter()
                .any(|event| matches!(event, ChartInputEvent::DrawingCreated(_)))
        );
        click(&mut chart, 380.0, 170.0);
        let events = chart.take_input_events();
        let [ChartInputEvent::DrawingCreated(callout)] = events[..] else {
            panic!("callout creation must notify the host: {events:?}");
        };
        assert_eq!(
            chart.drawing_text_edit().map(|session| session.0),
            Some(callout)
        );
        chart.commit_drawing_text_edit();
        assert!(chart.set_drawing_tool(Some(DrawingKind::AnchoredText), None, None));
        click(&mut chart, 210.0, 145.0);
        let events = chart.take_input_events();
        let [ChartInputEvent::DrawingCreated(anchored)] = events[..] else {
            panic!("anchored text creation must notify the host: {events:?}");
        };
        let point = chart.drawing_px(chart.drawing(anchored).unwrap()).unwrap()[0];
        assert!((point.0 - 210.0).abs() < 1e-4, "{point:?}");
        assert!((point.1 - 145.0).abs() < 1e-4, "{point:?}");
    }

    /// Touch placement follows the TradingView mobile model: the armed tool shows a reticle,
    /// a drag only aims it by the finger's delta, and a tap commits at the reticle — never
    /// under the finger.
    #[test]
    fn touch_armed_tool_shows_a_reticle_and_taps_commit_at_it() {
        let touch = |id, x, y, timestamp_ms| PointerInput {
            id,
            device: InputDevice::Touch,
            x,
            y,
            timestamp_ms,
            ..PointerInput::default()
        };
        let mut reference = chart();
        let mut chart = chart();
        chart.note_input_device(InputDevice::Touch);
        assert!(chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None));
        let pane = &chart.panes[0];
        let center = (chart.pane_w * 0.5, pane.top + pane.height * 0.5);
        assert_eq!(
            chart.crosshair,
            Some(center),
            "arming on touch shows the reticle at the pane center"
        );
        assert!(chart.touch_drawing_reticle());

        // A tap away from the reticle commits the first anchor AT the reticle.
        let finger = (center.0 + 120.0, center.1 - 60.0);
        chart.input_pointer_down(touch(1, finger.0, finger.1, 100.0), 1);
        chart.input_pointer_up(touch(1, finger.0, finger.1, 110.0));
        assert!(
            chart.pending_drawing().is_some(),
            "the tap placed the first anchor"
        );
        assert_eq!(chart.crosshair, Some(center), "the reticle stays visible");

        // A drag aims the reticle by the finger's delta and commits nothing.
        chart.input_pointer_down(touch(2, finger.0, finger.1, 200.0), 1);
        chart.input_pointer_move(touch(2, finger.0 + 30.0, finger.1 + 20.0, 210.0), true);
        chart.input_pointer_move(touch(2, finger.0 + 90.0, finger.1 + 70.0, 220.0), true);
        let aimed = (center.0 + 90.0, center.1 + 70.0);
        let cross = chart.crosshair.expect("the reticle tracks the drag");
        assert!(
            (cross.0 - aimed.0).abs() < 1e-9 && (cross.1 - aimed.1).abs() < 1e-9,
            "the reticle moved by the finger delta: {cross:?} vs {aimed:?}"
        );
        chart.input_pointer_up(touch(2, finger.0 + 90.0, finger.1 + 70.0, 230.0));
        assert!(
            chart.pending_drawing().is_some(),
            "the aim drag added no anchor"
        );
        assert!(
            chart
                .take_input_events()
                .iter()
                .all(|event| !matches!(event, ChartInputEvent::DrawingCreated(_))),
            "aiming creates nothing"
        );
        assert_eq!(chart.crosshair, Some(aimed));

        // The next tap commits the second anchor at the aimed reticle. The finished line
        // matches a mouse line clicked at the two reticle positions exactly: no anchor ever
        // landed under a finger.
        chart.input_pointer_down(touch(3, 80.0, 130.0, 300.0), 1);
        chart.input_pointer_up(touch(3, 80.0, 130.0, 310.0));
        let [ChartInputEvent::DrawingCreated(id)] = chart.take_input_events()[..] else {
            panic!("the second tap completed the line");
        };
        assert_eq!(chart.active_drawing_tool(), None, "one-shot tools disarm");
        assert_eq!(
            chart.crosshair, None,
            "the reticle hides once the tool finishes"
        );

        assert!(reference.set_drawing_tool(Some(DrawingKind::TrendLine), None, None));
        click(&mut reference, center.0, center.1);
        click(&mut reference, aimed.0, aimed.1);
        let expected = reference
            .drawing(reference.drawings()[0].id)
            .unwrap()
            .points
            .clone();
        assert_eq!(chart.drawing(id).unwrap().points, expected);
    }

    #[test]
    fn touch_drawing_drag_only_aims_and_never_pans_or_commits() {
        let touch = |id, x, y, timestamp_ms| PointerInput {
            id,
            device: InputDevice::Touch,
            x,
            y,
            timestamp_ms,
            ..PointerInput::default()
        };
        let mut chart = chart();
        chart.note_input_device(InputDevice::Touch);
        assert!(chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None));
        let reticle = chart.crosshair.expect("arming shows the reticle");
        let scroll = chart.scroll_position();

        chart.input_pointer_down(touch(1, 100.0, 100.0, 100.0), 1);
        chart.input_pointer_move(touch(1, 140.0, 150.0, 110.0), true);
        chart.input_pointer_move(touch(1, 180.0, 190.0, 120.0), true);
        chart.input_pointer_up(touch(1, 180.0, 190.0, 130.0));

        let cross = chart.crosshair.expect("the reticle stays after aiming");
        assert!(
            (cross.0 - (reticle.0 + 80.0)).abs() < 1e-9
                && (cross.1 - (reticle.1 + 90.0)).abs() < 1e-9,
            "the reticle moved by the finger delta: {cross:?}"
        );
        assert!(chart.drawings().is_empty() && chart.pending_drawing().is_none());
        assert_eq!(
            chart.scroll_position(),
            scroll,
            "an armed-tool drag never pans"
        );
        assert!(chart.take_input_events().is_empty());
    }

    #[test]
    fn touch_sequence_tool_appends_at_the_reticle_and_double_tap_finishes() {
        let touch = |id, x, y, timestamp_ms| PointerInput {
            id,
            device: InputDevice::Touch,
            x,
            y,
            timestamp_ms,
            ..PointerInput::default()
        };
        let mut reference = chart();
        let mut chart = chart();
        chart.note_input_device(InputDevice::Touch);
        assert!(chart.set_drawing_tool(Some(DrawingKind::Path), None, None));
        let first = chart.crosshair.expect("arming shows the reticle");

        // Anchor one: tap. Anchor two: aim, then tap. Both land on reticle positions.
        chart.input_pointer_down(touch(1, 90.0, 400.0, 100.0), 1);
        chart.input_pointer_up(touch(1, 90.0, 400.0, 110.0));
        chart.input_pointer_down(touch(2, 90.0, 400.0, 200.0), 1);
        chart.input_pointer_move(touch(2, 150.0, 340.0, 210.0), true);
        chart.input_pointer_up(touch(2, 150.0, 340.0, 220.0));
        let second = chart
            .crosshair
            .expect("the reticle kept the aimed position");
        chart.input_pointer_down(touch(3, 600.0, 60.0, 300.0), 1);
        chart.input_pointer_up(touch(3, 600.0, 60.0, 310.0));
        assert!(chart.drawing_create_active(), "two anchors are pending");

        // A rapid second tap at the same spot is the double-tap: it finishes the sequence at
        // the reticle and disarms, and the reticle hides.
        chart.input_pointer_down(touch(4, 600.0, 60.0, 400.0), 2);
        chart.input_pointer_up(touch(4, 600.0, 60.0, 410.0));
        let events = chart.take_input_events();
        let [ChartInputEvent::DrawingCreated(id)] = events[..] else {
            panic!("the double-tap finished the path: {events:?}");
        };
        assert_eq!(chart.active_drawing_tool(), None);
        assert_eq!(chart.crosshair, None);

        assert!(reference.set_drawing_tool(Some(DrawingKind::Path), None, None));
        reference.drawing_tool_activate(first.0, first.1, DrawingModifiers::default());
        reference.drawing_tool_activate(second.0, second.1, DrawingModifiers::default());
        reference.drawing_tool_activate(second.0, second.1, DrawingModifiers::default());
        reference.drawing_tool_finish();
        let expected = reference
            .drawing(reference.drawings()[0].id)
            .unwrap()
            .points
            .clone();
        assert_eq!(
            chart.drawing(id).unwrap().points,
            expected,
            "the double-tap adds the terminal anchor at the reticle, like a double-click"
        );
    }

    #[test]
    fn the_touch_reticle_survives_pointer_leave_and_hides_on_disarm() {
        let touch = |id, x, y, timestamp_ms| PointerInput {
            id,
            device: InputDevice::Touch,
            x,
            y,
            timestamp_ms,
            ..PointerInput::default()
        };
        let mut chart = chart();
        chart.note_input_device(InputDevice::Touch);
        assert!(chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None));
        let reticle = chart.crosshair.expect("arming shows the reticle");
        chart.input_pointer_down(touch(1, 120.0, 380.0, 100.0), 1);
        chart.input_pointer_up(touch(1, 120.0, 380.0, 110.0));
        chart.input_pointer_leave();
        assert_eq!(
            chart.crosshair,
            Some(reticle),
            "the reticle is placement state, not hover"
        );

        assert!(chart.cancel_drawing_tool());
        assert_eq!(chart.crosshair, None, "disarming hides the reticle");

        // Re-arming shows it again; a direct disarm hides it too.
        assert!(chart.set_drawing_tool(Some(DrawingKind::TrendLine), None, None));
        assert!(chart.crosshair.is_some());
        assert!(chart.set_drawing_tool(None, None, None));
        assert_eq!(chart.crosshair, None);
    }

    #[test]
    fn touch_double_tap_uses_touch_slop_and_dormant_tracking_tolerates_jitter() {
        let touch = |id, x, y, timestamp_ms| PointerInput {
            id,
            device: InputDevice::Touch,
            x,
            y,
            timestamp_ms,
            ..PointerInput::default()
        };
        let mut chart = chart();
        // Manually zoom the time scale, then double-tap the time axis 18px apart (within touch slop).
        chart.time_scale.set_bar_spacing(20.0);
        let time_y = chart.pane_h + 10.0;
        chart.input_pointer_down(touch(1, 200.0, time_y, 100.0), 1);
        chart.input_pointer_up(touch(1, 200.0, time_y, 120.0));
        chart.input_pointer_down(touch(2, 218.0, time_y, 260.0), 1);
        chart.input_pointer_up(touch(2, 218.0, time_y, 280.0));
        assert!(
            (chart.time_scale.bar_spacing() - 20.0).abs() > 1e-6,
            "touch double-tap 18px apart should reset the time scale"
        );

        // Long-press into dormant touch tracking, then tap with 3px fingertip jitter to dismiss.
        chart.input_pointer_down(touch(3, 180.0, 140.0, 400.0), 1);
        assert!(chart.input_tick(400.0 + TOUCH_LONG_PRESS_MS + 10.0));
        chart.input_pointer_up(touch(3, 180.0, 140.0, 850.0));
        assert!(chart.crosshair.is_some());
        chart.input_pointer_down(touch(4, 240.0, 140.0, 950.0), 1);
        chart.input_pointer_move(touch(4, 242.0, 141.0, 960.0), true);
        chart.input_pointer_up(touch(4, 242.0, 141.0, 970.0));
        assert_eq!(
            chart.crosshair, None,
            "small fingertip jitter should not block dismissing dormant touch tracking"
        );
    }

    #[test]
    fn lifting_primary_finger_after_pinch_does_not_leak_touch_hover_crosshair() {
        let touch = |id, x, y, timestamp_ms| PointerInput {
            id,
            device: InputDevice::Touch,
            x,
            y,
            timestamp_ms,
            ..PointerInput::default()
        };
        let mut chart = chart();
        chart.input_pointer_down(touch(1, 150.0, 150.0, 100.0), 1);
        chart.input_pointer_down(touch(2, 250.0, 150.0, 110.0), 1);
        chart.input_pointer_move(touch(2, 280.0, 150.0, 130.0), true);
        // Lift finger 1 (primary) while finger 2 remains and moves.
        chart.input_pointer_up(touch(1, 150.0, 150.0, 150.0));
        chart.input_pointer_move(touch(2, 290.0, 160.0, 170.0), true);
        assert_eq!(
            chart.crosshair, None,
            "remaining non-primary pinch finger must not trigger a phantom touch hover crosshair"
        );
    }
}
