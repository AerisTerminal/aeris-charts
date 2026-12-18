use super::*;
use crate::{
    AlertCondition, AlertHit, AlertHitPart, AlertLine, AlertLineStatus, AlertPriceScale,
    HitProfile, PriceScaleSide,
    axis_metrics::{AXIS_FONT_SCALE, AxisMetrics},
};
use aeris_charts_core::style::{
    DARK_ACTIVE_BG_RGB, DARK_BORDER_PRIMARY_RGB, DARK_DANGER_RGB, DARK_HOVER_BG_RGB,
    DARK_PRIMARY_RGB, DARK_TEXT_PRIMARY_RGB, DEFAULT_TEXT_SECONDARY_RGB, DEFAULT_WARNING_RGB,
    LIGHT_ACTIVE_BG_RGB, LIGHT_BORDER_PRIMARY_RGB, LIGHT_DANGER_RGB, LIGHT_HOVER_BG_RGB,
    LIGHT_PRIMARY_RGB, LIGHT_TEXT_PRIMARY_RGB, RADIUS_DF,
};

const ALERT_TRIGGERED: Color = Color::rgb(
    DEFAULT_WARNING_RGB.0,
    DEFAULT_WARNING_RGB.1,
    DEFAULT_WARNING_RGB.2,
);
const ALERT_EXPIRED: Color = Color::rgb(0x78, 0x7b, 0x86);
const ALERT_PILL_PAD_X: f64 = 8.0;
const ALERT_PILL_MAX_TEXT_WIDTH: f64 = 280.0;
const ALERT_PILL_EDGE_GAP: f64 = 18.0;
const ALERT_PILL_OUTER_MARGIN: f64 = 8.0;

#[derive(Clone, Copy)]
pub(crate) struct AlertCreateChip {
    pub(crate) pane_index: usize,
    pub(crate) price_scale: AlertPriceScale,
    pub(crate) price: f64,
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) size: f64,
}

struct AlertLineLayout {
    y: f64,
    badge_x: f64,
    badge_size: f64,
    pill_x: f64,
    pill_y: f64,
    pill_w: f64,
    pill_h: f64,
    remove_x: f64,
    remove_w: f64,
    display_text: String,
}

fn rect_hit(
    x: f64,
    y: f64,
    rect_x: f64,
    rect_y: f64,
    rect_w: f64,
    rect_h: f64,
    min_half: f64,
) -> bool {
    let cx = rect_x + rect_w / 2.0;
    let cy = rect_y + rect_h / 2.0;
    let half_w = (rect_w / 2.0).max(min_half);
    let half_h = (rect_h / 2.0).max(min_half);
    (x - cx).abs() <= half_w && (y - cy).abs() <= half_h
}

impl ChartEngine {
    pub(crate) fn alert_color(&self, status: AlertLineStatus) -> Color {
        match status {
            AlertLineStatus::Active => {
                let fallback = DEFAULT_TEXT_SECONDARY_RGB;
                Color::parse_css(&self.options.get().layout.muted_text_color)
                    .unwrap_or(Color::rgb(fallback.0, fallback.1, fallback.2))
                    .solid()
            }
            AlertLineStatus::Triggered => ALERT_TRIGGERED,
            AlertLineStatus::Expired => ALERT_EXPIRED,
        }
    }

    pub(crate) fn alert_create_chip(&self) -> Option<AlertCreateChip> {
        if !self.alert_state.create_button_visible
            || self.crosshair_is_linked()
            || self.replay_selecting()
            || self.touch_drawing_reticle()
            || self.crosshair_mode == CrosshairMode::Hidden
            || self.crosshair_suppressed_by_interaction()
            || !self.options.get().crosshair.horz_line.label_visible
        {
            return None;
        }
        let (x_css, y_css) = self.clamped_crosshair()?;
        let pane_index = self.pane_at_y(y_css)?;
        let (from, to) = self.visible_range_for_frame()?;
        let target = self.pane_default_scale_target(pane_index);
        let price_scale = AlertPriceScale::try_from(target).ok()?;
        let (side, strip_x, strip_width) = self.price_scale_axis_geometry(pane_index, target)?;
        let series = self.scale_formatter_source(pane_index, target)?;
        let scale = pane_scale(&self.panes[pane_index], target);
        if scale.is_empty() {
            return None;
        }
        let base = self.series_base_value(series.id, from)?;
        let snap_y = self.crosshair_snap(pane_index, x_css, y_css, from, to).1;
        let raw_price = scale.coordinate_to_price(snap_y, base);
        let min_move = series.price_format.min_move;
        let price = if min_move.is_finite() && min_move > 0.0 {
            (raw_price / min_move).round() * min_move
        } else {
            raw_price
        };
        let metrics = self.axis_metrics();
        let size = metrics.crosshair_price_tag_height();
        let pane = &self.panes[pane_index];
        let full_x = if side == PriceScaleSide::Right {
            strip_x - size
        } else {
            strip_x + strip_width
        };
        Some(AlertCreateChip {
            pane_index,
            price_scale,
            price,
            x: full_x - self.pane_left,
            y: metrics.crosshair_price_tag_center(snap_y, pane.top, pane.height),
            size,
        })
    }

    pub fn alert_create_hit_at(&self, x_css: f64, y_css: f64) -> bool {
        self.alert_create_hit_at_with_profile(x_css, y_css, HitProfile::PRECISION)
    }

    pub(crate) fn alert_create_hit_at_with_profile(
        &self,
        x_css: f64,
        y_css: f64,
        profile: HitProfile,
    ) -> bool {
        if !x_css.is_finite() || !y_css.is_finite() {
            return false;
        }
        let min_half = if profile == HitProfile::PRECISION {
            0.0
        } else {
            profile.control_half_size
        };
        self.alert_create_chip().is_some_and(|chip| {
            rect_hit(
                x_css,
                y_css,
                chip.x,
                chip.y - chip.size / 2.0,
                chip.size,
                chip.size,
                min_half,
            )
        })
    }

    pub fn activate_alert_create_at(&mut self, x_css: f64, y_css: f64) -> bool {
        self.activate_alert_create_at_with_profile(x_css, y_css, HitProfile::PRECISION)
    }

    pub(crate) fn activate_alert_create_at_with_profile(
        &mut self,
        x_css: f64,
        y_css: f64,
        profile: HitProfile,
    ) -> bool {
        let Some(chip) = self.alert_create_chip() else {
            return false;
        };
        let min_half = if profile == HitProfile::PRECISION {
            0.0
        } else {
            profile.control_half_size
        };
        if !rect_hit(
            x_css,
            y_css,
            chip.x,
            chip.y - chip.size / 2.0,
            chip.size,
            chip.size,
            min_half,
        ) {
            return false;
        }
        self.queue_alert_create_request(chip.pane_index, chip.price_scale, chip.price);
        true
    }

    pub(super) fn append_alert_create_chip(&mut self, frame: &mut AxisFrame) {
        let Some(chip) = self.alert_create_chip() else {
            return;
        };
        let labels = &mut frame.labels;
        let x = chip.x + self.pane_left;
        let background = css_color(
            &self
                .options
                .get()
                .crosshair
                .horz_line
                .label_background_color,
            CROSSHAIR_LABEL_BG,
        );
        // Hover restyles only — the chip stays visible whenever the crosshair is.
        // Pointer and hit rect share chart space (`alert_create_hit_at`), and every
        // crosshair move already rebuilds the axis, so no extra invalidation is needed.
        let hovered = self.crosshair.is_some_and(|(pointer_x, pointer_y)| {
            pointer_x >= chip.x
                && pointer_x <= chip.x + chip.size
                && (pointer_y - chip.y).abs() <= chip.size / 2.0
        });
        // Neutral hover: the fill lifts a step; the icon stays fixed white —
        // the chip fill is dark on both themes, so one color reads everywhere.
        // Never a blue fill — the button stays chrome, not a call to action.
        let fill = if hovered {
            background.lighten(0.3)
        } else {
            background
        };
        let glyph = Color::rgb(0xff, 0xff, 0xff);
        // The shared axis converter paints the icon after the container fill.
        labels.push(AxisLabel {
            text: String::new(),
            x: x + chip.size / 2.0,
            y: chip.y,
            color: glyph,
            align: AxisTextAlign::Center,
            midpoint: AxisTextMidpoint::Label,
            font_scale: AXIS_FONT_SCALE,
            bold: false,
            background: Some((x, chip.y - chip.size / 2.0, chip.size, chip.size, fill)),
            // Attached like before: rounded on the outer edge, square against
            // the price tag — no radius on the tag side, no outer border.
            background_corners: match chip.price_scale {
                AlertPriceScale::Left => AxisLabelCorners::RIGHT,
                AlertPriceScale::Right | AlertPriceScale::Overlay => AxisLabelCorners::LEFT,
            },
            measure_extra: 0.0,
            attach_group: None,
            border: None,
            open_border_side: None,
        });
        let side = chip.size * 0.9;
        let size = ((side * self.dpr).round() as u32)
            .clamp(1, aeris_charts_render::crosshair_icon::MAX_ICON_SIZE);
        if self
            .alert_state
            .create_icon
            .as_ref()
            .is_none_or(|icon| icon.width != size)
        {
            self.alert_state.create_icon =
                Some(aeris_charts_render::crosshair_icon::crosshair_icon(size));
        }
        frame.crosshair_action_icon = self.alert_state.create_icon.clone().map(|image| AxisIcon {
            x: x + (chip.size - side) / 2.0,
            y: chip.y - side / 2.0,
            side,
            image,
        });
    }

    fn alert_line_coordinate(
        &self,
        pane_index: usize,
        target: PriceScaleTarget,
        price: f64,
    ) -> Option<f64> {
        let pane = self.panes.get(pane_index)?;
        let coordinate = self.runtime_price_coordinate(pane_index, target, price)?;
        if !coordinate.is_finite() {
            return None;
        }
        let margin = pane.height.max(1.0);
        Some(coordinate.clamp(pane.top - margin, pane.top + pane.height + margin))
    }

    fn alert_line_is_active(&self, id: &crate::AlertId) -> bool {
        self.alert_state
            .hovered
            .as_ref()
            .is_some_and(|hit| &hit.id == id)
            || self
                .alert_state
                .pressed
                .as_ref()
                .is_some_and(|hit| &hit.id == id)
            || self.alert_state.selected.as_ref() == Some(id)
    }

    pub(crate) fn alert_line_title(&self, line: &AlertLine) -> String {
        if let Some(label) = line.label.as_deref().map(str::trim)
            && !label.is_empty()
        {
            return label.to_string();
        }
        let target = PriceScaleTarget::from(line.price_scale);
        let price = self
            .visible_range_for_frame()
            .and_then(|(from, _)| {
                let series = self.scale_formatter_source(line.pane_index, target)?;
                let scale = pane_scale(self.panes.get(line.pane_index)?, target);
                let base = self.series_base_value(series.id, from)?;
                Some(self.format_series_value(
                    series,
                    scale,
                    scale.price_to_logical_value(line.price, base),
                ))
            })
            .unwrap_or_else(|| self.format_scale_price(line.pane_index, target, line.price));
        let condition = match line.condition {
            AlertCondition::Crossing => "Crossing",
            AlertCondition::CrossingUp => "Crossing Up",
            AlertCondition::CrossingDown => "Crossing Down",
            AlertCondition::GreaterThan => "Greater Than",
            AlertCondition::LessThan => "Less Than",
        };
        format!("{condition} {price}")
    }

    fn truncate_alert_text(&self, text: &str, max_width: f64) -> String {
        let layout = &self.options.get().layout;
        let font_size = self.trading_marker_font_size();
        let measure = |candidate: &str| {
            self.measure_text_run(candidate, font_size, &layout.font_family, 400, false)
        };
        if measure(text) <= max_width {
            return text.to_string();
        }
        let ellipsis = "\u{2026}";
        let ellipsis_w = measure(ellipsis);
        if max_width <= ellipsis_w {
            return ellipsis.to_string();
        }
        let mut end = 0usize;
        for (idx, ch) in text.char_indices() {
            let next_end = idx + ch.len_utf8();
            if measure(&text[..next_end]) + ellipsis_w > max_width {
                break;
            }
            end = next_end;
        }
        let trimmed = text[..end].trim_end();
        format!("{trimmed}{ellipsis}")
    }

    fn alert_line_layout(&self, line: &AlertLine) -> Option<AlertLineLayout> {
        let target = PriceScaleTarget::from(line.price_scale);
        let y = self.alert_line_coordinate(line.pane_index, target, line.price)?;
        let badge_size = self.axis_metrics().price_tag_height();
        let badge_x = match line.price_scale {
            AlertPriceScale::Left => 0.0,
            AlertPriceScale::Right | AlertPriceScale::Overlay => {
                (self.pane_w - badge_size).max(0.0)
            }
        };

        let pill_h = self.trading_control_height();
        let remove_w = self.trading_close_width();
        let available_w = match line.price_scale {
            AlertPriceScale::Left => {
                let left = badge_size + ALERT_PILL_EDGE_GAP;
                (self.pane_w - ALERT_PILL_OUTER_MARGIN - left).max(remove_w + 32.0)
            }
            AlertPriceScale::Right | AlertPriceScale::Overlay => {
                let right = (badge_x - ALERT_PILL_EDGE_GAP).max(ALERT_PILL_OUTER_MARGIN);
                (right - ALERT_PILL_OUTER_MARGIN).max(remove_w + 32.0)
            }
        };
        let max_text_w = (available_w - remove_w - ALERT_PILL_PAD_X * 2.0)
            .clamp(24.0, ALERT_PILL_MAX_TEXT_WIDTH);
        let title = self.alert_line_title(line);
        let display_text = self.truncate_alert_text(&title, max_text_w);
        let layout = &self.options.get().layout;
        let text_w = self
            .measure_text_run(
                &display_text,
                self.trading_marker_font_size(),
                &layout.font_family,
                400,
                false,
            )
            .min(max_text_w);
        let text_cell_w = (text_w + ALERT_PILL_PAD_X * 2.0).ceil();
        let pill_w = (text_cell_w + remove_w).min(available_w);
        let pill_x = match line.price_scale {
            AlertPriceScale::Left => (badge_size + ALERT_PILL_EDGE_GAP)
                .min((self.pane_w - pill_w - ALERT_PILL_OUTER_MARGIN).max(ALERT_PILL_OUTER_MARGIN)),
            AlertPriceScale::Right | AlertPriceScale::Overlay => {
                let right = (badge_x - ALERT_PILL_EDGE_GAP).max(ALERT_PILL_OUTER_MARGIN);
                (right - pill_w).max(ALERT_PILL_OUTER_MARGIN)
            }
        };
        let pill_y = y - pill_h / 2.0;
        let remove_x = pill_x + pill_w - remove_w;

        Some(AlertLineLayout {
            y,
            badge_x,
            badge_size,
            pill_x,
            pill_y,
            pill_w,
            pill_h,
            remove_x,
            remove_w,
            display_text,
        })
    }

    pub fn alert_hit_at(&self, x_css: f64, y_css: f64) -> Option<AlertHit> {
        self.alert_hit_at_with_profile(x_css, y_css, HitProfile::PRECISION)
    }

    pub(crate) fn alert_hit_at_with_profile(
        &self,
        x_css: f64,
        y_css: f64,
        profile: HitProfile,
    ) -> Option<AlertHit> {
        if !x_css.is_finite() || !y_css.is_finite() || x_css < 0.0 || x_css > self.pane_w {
            return None;
        }
        let pane_index = self.pane_at_y(y_css)?;
        let control_min_half = if profile == HitProfile::PRECISION {
            0.0
        } else {
            profile.control_half_size
        };
        for line in self.alert_state.lines.iter().rev() {
            if line.pane_index != pane_index {
                continue;
            }
            let Some(layout) = self.alert_line_layout(line) else {
                continue;
            };
            if self.alert_line_is_active(&line.id) {
                if rect_hit(
                    x_css,
                    y_css,
                    layout.remove_x,
                    layout.pill_y,
                    layout.remove_w,
                    layout.pill_h,
                    control_min_half,
                ) {
                    return Some(AlertHit {
                        id: line.id.clone(),
                        part: AlertHitPart::RemoveButton,
                    });
                }
                if rect_hit(
                    x_css,
                    y_css,
                    layout.pill_x,
                    layout.pill_y,
                    layout.pill_w,
                    layout.pill_h,
                    control_min_half,
                ) {
                    return Some(AlertHit {
                        id: line.id.clone(),
                        part: AlertHitPart::Pill,
                    });
                }
            }
            if rect_hit(
                x_css,
                y_css,
                layout.badge_x,
                layout.y - layout.badge_size / 2.0,
                layout.badge_size,
                layout.badge_size,
                control_min_half,
            ) {
                return Some(AlertHit {
                    id: line.id.clone(),
                    part: AlertHitPart::Badge,
                });
            }
            if (y_css - layout.y).abs() <= profile.trading_line_tolerance {
                return Some(AlertHit {
                    id: line.id.clone(),
                    part: AlertHitPart::Line,
                });
            }
        }
        None
    }

    pub(super) fn build_alert_lines_frame(
        &self,
        pane_index: usize,
        pane_w_px: i32,
        hpr: f64,
        vpr: f64,
        out: &mut Vec<Prim>,
        points: &mut Vec<[f32; 2]>,
    ) {
        let mut active_lines = Vec::new();
        for line in &self.alert_state.lines {
            if line.pane_index != pane_index {
                continue;
            }
            let Some(layout) = self.alert_line_layout(line) else {
                continue;
            };
            let color = self.alert_color(line.status);
            out.push(Prim::HLine {
                y: (layout.y * vpr).round() as i32,
                x0: 0,
                x1: pane_w_px,
                width: 1f64.max(vpr.floor()) as i32,
                style: match line.status {
                    AlertLineStatus::Active => LineStyle::Dashed,
                    AlertLineStatus::Triggered => LineStyle::Solid,
                    AlertLineStatus::Expired => LineStyle::Dotted,
                },
                color,
            });
            self.push_alert_badge(
                out,
                line.price_scale,
                layout.badge_x,
                layout.y,
                layout.badge_size,
                color,
                hpr,
                vpr,
            );
            if self.alert_line_is_active(&line.id) {
                active_lines.push((line, layout));
            }
        }
        // Paint active hover/selected pills above all alert lines so a neighbor line never cuts
        // through an open alert pill box.
        for (line, layout) in active_lines {
            self.push_alert_endpoint(out, line.price_scale, &layout, hpr, vpr);
            self.push_alert_pill(out, points, line, &layout, hpr, vpr);
        }
    }

    fn push_alert_endpoint(
        &self,
        out: &mut Vec<Prim>,
        price_scale: AlertPriceScale,
        layout: &AlertLineLayout,
        hpr: f64,
        vpr: f64,
    ) {
        let light = self.surface_theme() == crate::ChartTheme::Light;
        let primary = if light {
            Color::rgb(
                LIGHT_PRIMARY_RGB.0,
                LIGHT_PRIMARY_RGB.1,
                LIGHT_PRIMARY_RGB.2,
            )
        } else {
            Color::rgb(DARK_PRIMARY_RGB.0, DARK_PRIMARY_RGB.1, DARK_PRIMARY_RGB.2)
        };
        let cx = match price_scale {
            AlertPriceScale::Left => {
                (layout.badge_x + layout.badge_size + 8.0).min(self.pane_w - 4.0)
            }
            AlertPriceScale::Right | AlertPriceScale::Overlay => (layout.badge_x - 8.0).max(4.0),
        };
        out.push(Prim::Circle {
            cx: (cx * hpr) as f32,
            cy: (layout.y * vpr) as f32,
            radius: (3.0 * vpr) as f32,
            fill: self.trading_chip_background(),
            stroke_width: (1.5 * vpr) as f32,
            stroke: primary,
        });
    }

    /// Renders the alert hover/selection pill on the chart surface with a crisp 1px border,
    /// `trading_control_rect` optical vertical text centering, a 1px vertical divider, and the
    /// exact trading close icon (`push_trading_close_icon`).
    fn push_alert_pill(
        &self,
        out: &mut Vec<Prim>,
        points: &mut Vec<[f32; 2]>,
        line: &AlertLine,
        layout: &AlertLineLayout,
        hpr: f64,
        vpr: f64,
    ) {
        let light = self.surface_theme() == crate::ChartTheme::Light;
        let surface = self.trading_chip_background();
        let border_color = if light {
            Color::rgb(
                LIGHT_BORDER_PRIMARY_RGB.0,
                LIGHT_BORDER_PRIMARY_RGB.1,
                LIGHT_BORDER_PRIMARY_RGB.2,
            )
        } else {
            Color::rgb(
                DARK_BORDER_PRIMARY_RGB.0,
                DARK_BORDER_PRIMARY_RGB.1,
                DARK_BORDER_PRIMARY_RGB.2,
            )
        };
        let text_color = Color::parse_css(&self.options.get().layout.text_color)
            .unwrap_or(if light {
                Color::rgb(
                    LIGHT_TEXT_PRIMARY_RGB.0,
                    LIGHT_TEXT_PRIMARY_RGB.1,
                    LIGHT_TEXT_PRIMARY_RGB.2,
                )
            } else {
                Color::rgb(
                    DARK_TEXT_PRIMARY_RGB.0,
                    DARK_TEXT_PRIMARY_RGB.1,
                    DARK_TEXT_PRIMARY_RGB.2,
                )
            })
            .solid();
        let danger_color = if light {
            Color::rgb(LIGHT_DANGER_RGB.0, LIGHT_DANGER_RGB.1, LIGHT_DANGER_RGB.2)
        } else {
            Color::rgb(DARK_DANGER_RGB.0, DARK_DANGER_RGB.1, DARK_DANGER_RGB.2)
        };
        let hover_bg = if light {
            Color::rgb(
                LIGHT_HOVER_BG_RGB.0,
                LIGHT_HOVER_BG_RGB.1,
                LIGHT_HOVER_BG_RGB.2,
            )
        } else {
            Color::rgb(
                DARK_HOVER_BG_RGB.0,
                DARK_HOVER_BG_RGB.1,
                DARK_HOVER_BG_RGB.2,
            )
        };
        let active_bg = if light {
            Color::rgb(
                LIGHT_ACTIVE_BG_RGB.0,
                LIGHT_ACTIVE_BG_RGB.1,
                LIGHT_ACTIVE_BG_RGB.2,
            )
        } else {
            Color::rgb(
                DARK_ACTIVE_BG_RGB.0,
                DARK_ACTIVE_BG_RGB.1,
                DARK_ACTIVE_BG_RGB.2,
            )
        };

        let ([marker_left, top, marker_right, bottom], text_y) =
            self.trading_control_rect(layout.pill_x, layout.pill_w, layout.y, hpr, vpr);
        let height_px = (bottom - top).max(1.0);
        let radius = (RADIUS_DF * hpr.min(vpr)).min(height_px / 2.0) as f32;
        let border = Self::trading_border_width(vpr);
        let center_y = (top + bottom) / 2.0;
        let close_left = (layout.remove_x * hpr).round();

        // Outer pill on the chart surface with a crisp 1px theme border.
        out.push(Prim::RoundRect {
            x: marker_left as f32,
            y: top as f32,
            w: (marker_right - marker_left) as f32,
            h: height_px as f32,
            radii: [radius; 4],
            fill: surface,
            border_width: border as f32,
            border_color,
        });

        let remove_hovered = self
            .alert_state
            .hovered
            .as_ref()
            .is_some_and(|hit| hit.id == line.id && hit.part == AlertHitPart::RemoveButton);
        let remove_pressed = self
            .alert_state
            .pressed
            .as_ref()
            .is_some_and(|hit| hit.id == line.id && hit.part == AlertHitPart::RemoveButton);
        if remove_pressed || remove_hovered {
            let fill = if remove_pressed { active_bg } else { hover_bg };
            let inner = (radius - border as f32).max(0.0);
            out.push(Prim::RoundRect {
                x: (close_left + border) as f32,
                y: (top + border) as f32,
                w: (marker_right - close_left - 2.0 * border).max(1.0) as f32,
                h: (height_px - 2.0 * border).max(1.0) as f32,
                radii: [0.0, inner, inner, 0.0],
                fill,
                border_width: 0.0,
                border_color: fill,
            });
        }

        // 1px vertical divider between title and close button.
        out.push(Prim::Rect {
            rect: IRect {
                x: close_left as i32,
                y: (top + border) as i32,
                w: border.round().max(1.0) as i32,
                h: (height_px - 2.0 * border).round().max(1.0) as i32,
            },
            color: border_color,
        });

        // Title text optically centered using the shared trading text box anchor.
        let font_size = self.trading_marker_font_size();
        out.push(Prim::Text {
            x: ((marker_left + border + close_left) / 2.0) as f32,
            y: text_y as f32,
            text: layout.display_text.clone(),
            color: text_color,
            size: (font_size * vpr) as f32,
            family: self.options.get().layout.font_family.clone(),
            align: TextAlign::Center,
            weight: 400,
            italic: false,
        });

        // Exact trading close icon (`push_trading_close_icon`) centered in the right cell.
        let icon_color = if remove_pressed || remove_hovered {
            danger_color
        } else {
            text_color
        };
        self.push_trading_close_icon(
            out,
            points,
            ((close_left + marker_right) / 2.0, center_y),
            icon_color,
            hpr,
            vpr,
        );
    }

    /// The badge that names the line: a square chip attached to the pane-facing edge of the
    /// alert's price tag, carrying a bell. It mirrors the crosshair's create chip — rounded on
    /// its outer edge, square against the price tag — so the pair reads as one attached control
    /// and the price tag itself is free to show nothing but the price, like every other tag.
    #[allow(clippy::too_many_arguments)]
    fn push_alert_badge(
        &self,
        out: &mut Vec<Prim>,
        price_scale: AlertPriceScale,
        left: f64,
        y: f64,
        size: f64,
        color: Color,
        hpr: f64,
        vpr: f64,
    ) {
        let radius = AxisMetrics::tag_radius_px(vpr);
        let radii = match price_scale {
            AlertPriceScale::Left => [0.0, radius, radius, 0.0],
            AlertPriceScale::Right | AlertPriceScale::Overlay => [radius, 0.0, 0.0, radius],
        };
        out.push(Prim::RoundRect {
            x: (left * hpr) as f32,
            y: ((y - size / 2.0) * vpr) as f32,
            w: (size * hpr) as f32,
            h: (size * vpr) as f32,
            radii,
            fill: color,
            border_width: 0.0,
            border_color: color,
        });
        self.push_alert_bell(
            out,
            left + size / 2.0,
            y,
            size * 0.52,
            color.contrast_text_over(self.chart_surface_color()),
            hpr,
            vpr,
        );
    }

    /// A bell built from prims rather than a glyph: the badge has to read as an alert in every
    /// embedding, and the host's `font_family` is not guaranteed to carry a bell character.
    #[allow(clippy::too_many_arguments)] // center/size/color/scale map 1:1 onto the drawn glyph
    fn push_alert_bell(
        &self,
        out: &mut Vec<Prim>,
        center_x: f64,
        center_y: f64,
        size: f64,
        color: Color,
        hpr: f64,
        vpr: f64,
    ) {
        let width = size * 0.68;
        let body_h = size * 0.72;
        let top = center_y - size / 2.0;
        // Dome-topped body: a rounded rect whose top radii are half its width.
        out.push(Prim::RoundRect {
            x: ((center_x - width / 2.0) * hpr) as f32,
            y: (top * vpr) as f32,
            w: (width * hpr) as f32,
            h: (body_h * vpr) as f32,
            radii: [
                (width / 2.0 * hpr) as f32,
                (width / 2.0 * hpr) as f32,
                0.0,
                0.0,
            ],
            fill: color,
            border_width: 0.0,
            border_color: color,
        });
        // Rim, wider than the body, then the clapper below it.
        let rim_w = size * 0.94;
        let rim_h = (size * 0.15).max(1.0);
        out.push(Prim::Rect {
            rect: IRect {
                x: ((center_x - rim_w / 2.0) * hpr).round() as i32,
                y: ((top + body_h) * vpr).round() as i32,
                w: (rim_w * hpr).round() as i32,
                h: (rim_h * vpr).round().max(1.0) as i32,
            },
            color,
        });
        out.push(Prim::Circle {
            cx: (center_x * hpr) as f32,
            cy: ((top + body_h + rim_h + size * 0.1) * vpr) as f32,
            radius: (size * 0.13).max(1.0) as f32 * vpr as f32,
            fill: color,
            stroke_width: 0.0,
            stroke: color,
        });
    }
}
