//! Canonical Aeris styling tokens shared by every rendering backend.

include!(concat!(env!("OUT_DIR"), "/style_tokens.rs"));

/// The canonical 1 CSS px border width in device pixels with browser border semantics: whole
/// device pixels, rounded down, never thinner than one. At DPR 1 and 1.5 this is one device
/// pixel; at DPR 2, two.
pub fn border_width_device_px(pixel_ratio: f64) -> f64 {
    (BORDER_WIDTH * pixel_ratio).floor().max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brand_border_snaps_like_a_browser_border() {
        for (ratio, expected) in [(1.0, 1.0), (1.25, 1.0), (1.5, 1.0), (2.0, 2.0), (3.0, 3.0)] {
            assert_eq!(border_width_device_px(ratio), expected, "dpr {ratio}");
        }
    }

    /// The generated constants carry the Aeris platform design system's values (`CSS.md`) exactly.
    #[test]
    fn design_system_tokens_are_exact() {
        assert_eq!(DEFAULT_THEME_NAME, "dark");
        assert_eq!(BORDER_WIDTH, 1.0);
        assert_eq!(
            [
                RADIUS_XS,
                RADIUS_SM,
                RADIUS_DF,
                RADIUS_LG,
                RADIUS_XL,
                RADIUS_FULL
            ],
            [1.0, 2.0, 3.0, 4.0, 6.0, 9999.0]
        );

        let light = [
            (LIGHT_SURFACE_PRIMARY_CSS, "#ffffff"),
            (LIGHT_SURFACE_SECONDARY_CSS, "#eeeeee"),
            (LIGHT_SURFACE_CONTROL_CSS, "#f5f6f7"),
            (LIGHT_BORDER_PRIMARY_CSS, "#c3c3c3"),
            (LIGHT_BORDER_PRIMARY_HOVER_CSS, "#9b9b9b"),
            (LIGHT_BORDER_SECONDARY_CSS, "#c3c3c3"),
            (LIGHT_BORDER_SECONDARY_HOVER_CSS, "#8a8a8a"),
            (LIGHT_TEXT_PRIMARY_CSS, "#222222"),
            (LIGHT_TEXT_SECONDARY_CSS, "#646465"),
            (LIGHT_TEXT_TERTIARY_CSS, "#b8b8b8"),
            (LIGHT_TEXT_DIM_CSS, "#808080"),
            (LIGHT_TEXT_INVERSE_CSS, "#ffffff"),
            (LIGHT_TEXT_POSITIVE_CSS, "#089981"),
            (LIGHT_TEXT_NEGATIVE_CSS, "#f7525f"),
            (LIGHT_TEXT_DANGER_CSS, "#f7525f"),
            (LIGHT_TEXT_WARNING_CSS, "#ff6900"),
            (LIGHT_HOVER_BG_CSS, "#f2f2f2"),
            (LIGHT_ACTIVE_BG_CSS, "#ebebeb"),
            (LIGHT_HOVER_BG_SECONDARY_CSS, "#dcdcdc"),
            (LIGHT_ACTIVE_BG_SECONDARY_CSS, "#d0d0d0"),
            (LIGHT_DISABLED_BG_CSS, "#f0f0f0"),
            (LIGHT_PRIMARY_CSS, "#2563eb"),
            (LIGHT_PRIMARY_ACTIVE_CSS, "#0050b2"),
            (LIGHT_RING_PRIMARY_CSS, "#2563eb"),
            (LIGHT_DANGER_CSS, "#f7525f"),
            (LIGHT_DANGER_FOREGROUND_CSS, "#ffffff"),
            (LIGHT_WARNING_CSS, "#ff6900"),
            (LIGHT_WARNING_HOVER_CSS, "#e05c00"),
            (LIGHT_WARNING_FOREGROUND_CSS, "#ffffff"),
            (LIGHT_BUTTON_INVERSE_BG_CSS, "#0b110d"),
            (LIGHT_BUTTON_INVERSE_TEXT_CSS, "#ffffff"),
            (LIGHT_BUTTON_INVERSE_HOVER_CSS, "#252d2b"),
            (LIGHT_TONE_STONE_CSS, "#6b6b68"),
            (LIGHT_TONE_BLUE_CSS, "#1f6fc1"),
            (LIGHT_TONE_GOLD_CSS, "#9a6200"),
            (LIGHT_TONE_VIOLET_CSS, "#7a3fc4"),
            (LIGHT_POSITIVE_CSS, "#089981"),
            (LIGHT_NEGATIVE_CSS, "#f7525f"),
            (LIGHT_INDIGO_CSS, "#615fff"),
            (LIGHT_PURPLE_CSS, "#ad46ff"),
            (LIGHT_SWATCH_GRAY_CSS, "#6b7280"),
            (LIGHT_SWATCH_BLUE_CSS, "#335cff"),
            (LIGHT_SWATCH_ORANGE_CSS, "#ff7a45"),
            (LIGHT_SWATCH_RED_CSS, "#f7525f"),
            (LIGHT_SWATCH_GREEN_CSS, "#089981"),
            (LIGHT_SWATCH_AMBER_CSS, "#f5a623"),
            (LIGHT_SWATCH_VIOLET_CSS, "#7c4dff"),
            (LIGHT_SWATCH_SKY_CSS, "#45b8f2"),
            (LIGHT_SWATCH_DEFAULT_CSS, "#335cff"),
            (LIGHT_SESSION_PLAN_LEVEL_CSS, "#f5a623"),
        ];
        let dark = [
            (DARK_SURFACE_PRIMARY_CSS, "#000000"),
            (DARK_SURFACE_SECONDARY_CSS, "#1c1c1c"),
            (DARK_SURFACE_CONTROL_CSS, "#191917"),
            (DARK_BORDER_PRIMARY_CSS, "#333333"),
            (DARK_BORDER_PRIMARY_HOVER_CSS, "#444444"),
            (DARK_BORDER_SECONDARY_CSS, "#555555"),
            (DARK_BORDER_SECONDARY_HOVER_CSS, "#888888"),
            (DARK_TEXT_PRIMARY_CSS, "#eeeeee"),
            (DARK_TEXT_SECONDARY_CSS, "#b5b5b5"),
            (DARK_TEXT_TERTIARY_CSS, "#5c5c5c"),
            (DARK_TEXT_DIM_CSS, "#8c8c8c"),
            (DARK_TEXT_INVERSE_CSS, "#ffffff"),
            (DARK_TEXT_POSITIVE_CSS, "#089981"),
            (DARK_TEXT_NEGATIVE_CSS, "#f7525f"),
            (DARK_TEXT_DANGER_CSS, "#f7525f"),
            (DARK_TEXT_WARNING_CSS, "#ffb86a"),
            (DARK_HOVER_BG_CSS, "#272727"),
            (DARK_ACTIVE_BG_CSS, "#2e2e2e"),
            (DARK_HOVER_BG_SECONDARY_CSS, "#262626"),
            (DARK_ACTIVE_BG_SECONDARY_CSS, "#303030"),
            (DARK_DISABLED_BG_CSS, "#1e1e1e"),
            (DARK_PRIMARY_CSS, "#2563eb"),
            (DARK_PRIMARY_ACTIVE_CSS, "#0050b2"),
            (DARK_RING_PRIMARY_CSS, "#2563eb"),
            (DARK_DANGER_CSS, "#f7525f"),
            (DARK_DANGER_FOREGROUND_CSS, "#ffffff"),
            (DARK_WARNING_CSS, "#ff6900"),
            (DARK_WARNING_HOVER_CSS, "#ff7b1f"),
            (DARK_WARNING_FOREGROUND_CSS, "#ffffff"),
            (DARK_BUTTON_INVERSE_BG_CSS, "#ffffff"),
            (DARK_BUTTON_INVERSE_TEXT_CSS, "#000000"),
            (DARK_BUTTON_INVERSE_HOVER_CSS, "#eeeeee"),
            (DARK_TONE_STONE_CSS, "#858582"),
            (DARK_TONE_BLUE_CSS, "#68a5df"),
            (DARK_TONE_GOLD_CSS, "#d4a65a"),
            (DARK_TONE_VIOLET_CSS, "#b48ae6"),
            (DARK_POSITIVE_CSS, "#089981"),
            (DARK_NEGATIVE_CSS, "#f7525f"),
            (DARK_INDIGO_CSS, "#615fff"),
            (DARK_PURPLE_CSS, "#ad46ff"),
        ];
        for (actual, expected) in light.into_iter().chain(dark) {
            assert_eq!(actual, expected);
        }
        assert_eq!(DEFAULT_WARNING_RGB, (0xff, 0x69, 0x00));
        assert_eq!(DEFAULT_POSITIVE_RGB, (0x08, 0x99, 0x81));
        assert_eq!(DEFAULT_NEGATIVE_RGB, (0xf7, 0x52, 0x5f));
        assert_eq!(DEFAULT_PRIMARY_RGB, (0x25, 0x63, 0xeb));

        // Derived `color-mix(in srgb, A p%, B)` tokens match exact sRGB rounding.
        let mix = |a: (u8, u8, u8), b: (u8, u8, u8), p: f64| {
            let channel =
                |x: u8, y: u8| (f64::from(x) * p + f64::from(y) * (1.0 - p)).round() as u8;
            (channel(a.0, b.0), channel(a.1, b.1), channel(a.2, b.2))
        };
        assert_eq!(
            LIGHT_PRIMARY_SUBTLE_RGB,
            mix(LIGHT_PRIMARY_RGB, LIGHT_SURFACE_PRIMARY_RGB, 0.12)
        );
        assert_eq!(
            DARK_PRIMARY_SUBTLE_RGB,
            mix(DARK_PRIMARY_RGB, DARK_SURFACE_PRIMARY_RGB, 0.22)
        );
        assert_eq!(
            LIGHT_PRIMARY_DISABLED_RGB,
            mix(LIGHT_PRIMARY_RGB, LIGHT_SURFACE_PRIMARY_RGB, 0.30)
        );
        assert_eq!(
            DARK_PRIMARY_DISABLED_RGB,
            mix(DARK_PRIMARY_RGB, DARK_SURFACE_PRIMARY_RGB, 0.35)
        );
        assert_eq!(
            LIGHT_PRIMARY_DISABLED_FOREGROUND_RGB,
            mix(LIGHT_PRIMARY_RGB, LIGHT_SURFACE_PRIMARY_RGB, 0.65)
        );
        assert_eq!(
            DARK_PRIMARY_DISABLED_FOREGROUND_RGB,
            mix(DARK_PRIMARY_RGB, (0xff, 0xff, 0xff), 0.65)
        );
        assert_eq!(
            LIGHT_DANGER_HOVER_RGB,
            mix(LIGHT_DANGER_RGB, (0x00, 0x00, 0x00), 0.90)
        );
        assert_eq!(
            DARK_DANGER_HOVER_RGB,
            mix(DARK_DANGER_RGB, (0xff, 0xff, 0xff), 0.85)
        );
        assert_eq!(
            LIGHT_DANGER_DISABLED_RGB,
            mix(LIGHT_DANGER_RGB, LIGHT_SURFACE_PRIMARY_RGB, 0.25)
        );
        assert_eq!(
            DARK_DANGER_DISABLED_RGB,
            mix(DARK_DANGER_RGB, DARK_SURFACE_PRIMARY_RGB, 0.35)
        );
        assert_eq!(
            LIGHT_DANGER_DISABLED_FOREGROUND_RGB,
            mix(LIGHT_DANGER_RGB, LIGHT_SURFACE_PRIMARY_RGB, 0.65)
        );
        assert_eq!(
            DARK_DANGER_DISABLED_FOREGROUND_RGB,
            mix(DARK_DANGER_RGB, DARK_SURFACE_PRIMARY_RGB, 0.70)
        );
        assert_eq!(
            LIGHT_DANGER_RING_RGB,
            mix(LIGHT_DANGER_RGB, LIGHT_SURFACE_PRIMARY_RGB, 0.25)
        );
        assert_eq!(
            DARK_DANGER_RING_RGB,
            mix(DARK_DANGER_RGB, DARK_SURFACE_PRIMARY_RGB, 0.45)
        );
        assert_eq!(
            LIGHT_WARNING_SUBTLE_RGB,
            mix(LIGHT_WARNING_RGB, LIGHT_SURFACE_PRIMARY_RGB, 0.12)
        );
        assert_eq!(
            DARK_WARNING_SUBTLE_RGB,
            mix(DARK_WARNING_RGB, DARK_SURFACE_PRIMARY_RGB, 0.20)
        );
        assert_eq!(
            LIGHT_POSITIVE_SUBTLE_RGB,
            mix(LIGHT_POSITIVE_RGB, LIGHT_SURFACE_PRIMARY_RGB, 0.12)
        );
        assert_eq!(
            DARK_POSITIVE_SUBTLE_RGB,
            mix(DARK_POSITIVE_RGB, DARK_SURFACE_PRIMARY_RGB, 0.20)
        );
        assert_eq!(
            LIGHT_NEGATIVE_SUBTLE_RGB,
            mix(LIGHT_NEGATIVE_RGB, LIGHT_SURFACE_PRIMARY_RGB, 0.12)
        );
        assert_eq!(
            DARK_NEGATIVE_SUBTLE_RGB,
            mix(DARK_NEGATIVE_RGB, DARK_SURFACE_PRIMARY_RGB, 0.20)
        );
        assert_eq!(
            LIGHT_INDIGO_SUBTLE_RGB,
            mix(LIGHT_INDIGO_RGB, LIGHT_SURFACE_PRIMARY_RGB, 0.12)
        );
        assert_eq!(
            DARK_INDIGO_SUBTLE_RGB,
            mix(DARK_INDIGO_RGB, DARK_SURFACE_PRIMARY_RGB, 0.20)
        );
        assert_eq!(
            LIGHT_PURPLE_SUBTLE_RGB,
            mix(LIGHT_PURPLE_RGB, LIGHT_SURFACE_PRIMARY_RGB, 0.12)
        );
        assert_eq!(
            DARK_PURPLE_SUBTLE_RGB,
            mix(DARK_PURPLE_RGB, DARK_SURFACE_PRIMARY_RGB, 0.20)
        );
        // `--primary-hover` is `--primary` at 80%; order-book and footprint bars fill at 0.6.
        assert_eq!(PRIMARY_HOVER_ALPHA, 204);
        assert_eq!(ORDER_BOOK_FILL_ALPHA, 153);

        // Chart roles are aliases of design-system tokens.
        assert_eq!(LIGHT_AXIS_TEXT_CSS, LIGHT_TEXT_PRIMARY_CSS);
        assert_eq!(DARK_AXIS_TEXT_CSS, DARK_TEXT_PRIMARY_CSS);
        assert_eq!(LIGHT_CROSSHAIR_LABEL_CSS, LIGHT_BUTTON_INVERSE_BG_CSS);
        assert_eq!(DARK_CROSSHAIR_LABEL_CSS, DARK_ACTIVE_BG_CSS);
        assert_eq!(LIGHT_SEPARATOR_HOVER_CSS, LIGHT_BORDER_PRIMARY_HOVER_CSS);
        assert_eq!(DARK_SEPARATOR_HOVER_CSS, DARK_BORDER_PRIMARY_HOVER_CSS);
        assert_eq!(DEFAULT_SURFACE_PRIMARY_CSS, DARK_SURFACE_PRIMARY_CSS);
        assert_eq!(DEFAULT_SEPARATOR_HOVER_CSS, DARK_SEPARATOR_HOVER_CSS);
    }

    /// WCAG 2 relative luminance of an opaque sRGB color.
    fn relative_luminance((r, g, b): (u8, u8, u8)) -> f64 {
        let linear = |channel: u8| {
            let srgb = f64::from(channel) / 255.0;
            if srgb <= 0.04045 {
                srgb / 12.92
            } else {
                ((srgb + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    }

    fn contrast_ratio(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
        let (a, b) = (relative_luminance(a), relative_luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Every text and focus role a general or financial chart paints on a theme surface keeps its
    /// WCAG 2.2 AA ratio: 4.5:1 for normal-size text (1.4.3) and 3:1 for the focus/selection ring
    /// (1.4.11). Surfaces are the chart pane (`--surface-primary`) and `--surface-secondary`, which
    /// is also the floating card fill. Text also sits on `--hover-bg` (drawing note placeholders).
    /// Content fills are covered where labels pick black or white per fill.
    #[test]
    fn theme_text_and_focus_tokens_meet_wcag_aa_on_every_chart_surface() {
        const TEXT: f64 = 4.5;
        const NON_TEXT: f64 = 3.0;
        let themes = [
            (
                "light",
                [LIGHT_SURFACE_PRIMARY_RGB, LIGHT_SURFACE_SECONDARY_RGB],
                [LIGHT_HOVER_BG_RGB, LIGHT_SURFACE_SECONDARY_RGB],
                LIGHT_TEXT_PRIMARY_RGB,
                LIGHT_TEXT_SECONDARY_RGB,
                LIGHT_SURFACE_SECONDARY_RGB,
                LIGHT_TEXT_SECONDARY_RGB,
                LIGHT_PRIMARY_RGB,
                LIGHT_TEXT_INVERSE_RGB,
            ),
            (
                "dark",
                [DARK_SURFACE_PRIMARY_RGB, DARK_SURFACE_SECONDARY_RGB],
                [DARK_HOVER_BG_RGB, DARK_SURFACE_SECONDARY_RGB],
                DARK_TEXT_PRIMARY_RGB,
                DARK_TEXT_SECONDARY_RGB,
                DARK_SURFACE_SECONDARY_RGB,
                DARK_TEXT_SECONDARY_RGB,
                DARK_PRIMARY_RGB,
                DARK_TEXT_INVERSE_RGB,
            ),
        ];
        for (
            theme,
            surfaces,
            text_tones,
            foreground,
            muted,
            popover,
            popover_muted,
            primary,
            on_primary,
        ) in themes
        {
            let mut pairs = Vec::new();
            for tone in text_tones {
                pairs.push(("primary text on a tone", foreground, tone, TEXT));
                pairs.push(("secondary text on a tone", muted, tone, TEXT));
            }
            for surface in surfaces {
                pairs.push((
                    "primary text (axes, legend, labels)",
                    foreground,
                    surface,
                    TEXT,
                ));
                pairs.push(("focus and selection ring", primary, surface, NON_TEXT));
            }
            pairs.push(("secondary text on chart surface", muted, surfaces[0], TEXT));
            pairs.push(("popover secondary text", popover_muted, popover, TEXT));
            pairs.push(("primary-foreground text", on_primary, primary, TEXT));
            for (role, fg, bg, threshold) in pairs {
                let ratio = contrast_ratio(fg, bg);
                assert!(
                    ratio >= threshold,
                    "{theme} {role}: {fg:?} on {bg:?} is {ratio:.2}:1, below {threshold}:1"
                );
            }
        }
    }
}
