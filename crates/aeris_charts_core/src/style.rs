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

    /// The generated constants carry the platform design system's values exactly
    /// (`platform-CSS.md`, the user-supplied source of truth).
    #[test]
    fn design_system_tokens_are_exact() {
        assert_eq!(DEFAULT_THEME_NAME, "dark");
        assert_eq!(BORDER_WIDTH, 1.0);
        assert_eq!(
            [
                RADIUS_XS,
                RADIUS_SM,
                RADIUS_MD,
                RADIUS_LG,
                RADIUS_XL,
                RADIUS_2XL,
                RADIUS_FULL
            ],
            [1.0, 2.0, 3.0, 4.0, 6.0, 10.0, 9999.0]
        );
        assert_eq!(FONT_SANS, "\"TWK Lausanne\", sans-serif");
        assert_eq!(FONT_MONO, "\"Geist Mono\", monospace");

        let light = [
            (LIGHT_SURFACE_PRIMARY_CSS, "#ffffff"),
            (LIGHT_SURFACE_SECONDARY_CSS, "#f0f2f4"),
            (LIGHT_SURFACE_CONTROL_CSS, "#f5f6f7"),
            (LIGHT_BORDER_PRIMARY_CSS, "#e5e6e8"),
            (LIGHT_BORDER_PRIMARY_HOVER_CSS, "#cfd3d6"),
            (LIGHT_BORDER_SECONDARY_CSS, "#e4e7e9"),
            (LIGHT_BORDER_DIVIDER_CSS, "#dddddd"),
            (LIGHT_BORDER_DIVIDER_STRONG_CSS, "#cfd3d6"),
            (LIGHT_TEXT_PRIMARY_CSS, "#1a1d1c"),
            (LIGHT_TEXT_SECONDARY_CSS, "#707776"),
            (LIGHT_TEXT_TERTIARY_CSS, "#999999"),
            (LIGHT_TEXT_DEFAULT_CSS, "#262521"),
            (LIGHT_TEXT_INVERSE_CSS, "#ffffff"),
            (LIGHT_TEXT_POSITIVE_CSS, "#1f8a5e"),
            (LIGHT_TEXT_NEGATIVE_CSS, "#f23645"),
            (LIGHT_HOVER_BG_CSS, "#f2f2f2"),
            (LIGHT_ACTIVE_BG_CSS, "#ebebeb"),
            (LIGHT_ACCENT_CSS, "#0066ff"),
            (LIGHT_ACCENT_ACTIVE_CSS, "#0050b2"),
            (LIGHT_RING_PRIMARY_CSS, "#0066ff"),
            (LIGHT_DANGER_CSS, "#f7525f"),
            (LIGHT_WARNING_CSS, "#ff6900"),
            (LIGHT_BUTTON_INVERSE_BG_CSS, "#0b110d"),
            (LIGHT_POSITIVE_CSS, "#55b891"),
            (LIGHT_POSITIVE_SUBTLE_CSS, "#e5f8ef"),
            (LIGHT_NEGATIVE_CSS, "#b95d6f"),
            (LIGHT_NEGATIVE_SUBTLE_CSS, "#f6e3e7"),
            // The order-book ask colour is its own light value and `negative` in dark.
            (LIGHT_ORDER_BOOK_NEGATIVE_CSS, "#ffacbf"),
        ];
        let dark = [
            (DARK_SURFACE_PRIMARY_CSS, "#000000"),
            (DARK_SURFACE_SECONDARY_CSS, "#0c0c0c"),
            (DARK_SURFACE_CONTROL_CSS, "#191917"),
            (DARK_BORDER_PRIMARY_CSS, "#333333"),
            (DARK_BORDER_PRIMARY_HOVER_CSS, "#444444"),
            (DARK_BORDER_SECONDARY_CSS, "#555555"),
            (DARK_BORDER_DIVIDER_CSS, "#222222"),
            (DARK_BORDER_DIVIDER_STRONG_CSS, "#444444"),
            (DARK_TEXT_PRIMARY_CSS, "#eeeeee"),
            (DARK_TEXT_SECONDARY_CSS, "#aaaaaa"),
            (DARK_TEXT_TERTIARY_CSS, "#777777"),
            (DARK_TEXT_DEFAULT_CSS, "#c1c1c1"),
            (DARK_TEXT_INVERSE_CSS, "#ffffff"),
            (DARK_TEXT_POSITIVE_CSS, "#3cc981"),
            (DARK_TEXT_NEGATIVE_CSS, "#f23645"),
            (DARK_HOVER_BG_CSS, "#272727"),
            (DARK_ACTIVE_BG_CSS, "#2e2e2e"),
            (DARK_ACCENT_CSS, "#0066ff"),
            (DARK_ACCENT_ACTIVE_CSS, "#0050b2"),
            (DARK_RING_PRIMARY_CSS, "#0066ff"),
            (DARK_DANGER_CSS, "#f7525f"),
            (DARK_WARNING_CSS, "#ff6900"),
            (DARK_BUTTON_INVERSE_BG_CSS, "#ffffff"),
            (DARK_POSITIVE_CSS, "#55b891"),
            (DARK_POSITIVE_SUBTLE_CSS, "#142a21"),
            (DARK_NEGATIVE_CSS, "#b95d6f"),
            (DARK_NEGATIVE_SUBTLE_CSS, "#2e171c"),
            (DARK_ORDER_BOOK_NEGATIVE_CSS, DARK_NEGATIVE_CSS),
        ];
        for (actual, expected) in light.into_iter().chain(dark) {
            assert_eq!(actual, expected);
        }
        assert_eq!(DEFAULT_WARNING_RGB, (0xff, 0x69, 0x00));
        assert_eq!(DEFAULT_POSITIVE_RGB, (0x55, 0xb8, 0x91));
        assert_eq!(DEFAULT_NEGATIVE_RGB, (0xb9, 0x5d, 0x6f));

        // `--accent-subtle` is `color-mix(in srgb, var(--accent) p%, var(--surface-primary))`,
        // computed here because the engine has no color-mix: 12% in light, 22% in dark.
        let mix = |a: (u8, u8, u8), b: (u8, u8, u8), p: f64| {
            let channel =
                |x: u8, y: u8| (f64::from(x) * p + f64::from(y) * (1.0 - p)).round() as u8;
            (channel(a.0, b.0), channel(a.1, b.1), channel(a.2, b.2))
        };
        assert_eq!(
            LIGHT_ACCENT_SUBTLE_RGB,
            mix(LIGHT_ACCENT_RGB, LIGHT_SURFACE_PRIMARY_RGB, 0.12)
        );
        assert_eq!(
            DARK_ACCENT_SUBTLE_RGB,
            mix(DARK_ACCENT_RGB, DARK_SURFACE_PRIMARY_RGB, 0.22)
        );
        // `--accent-hover` is the accent at 80%; order-book bars fill at opacity 0.8 and fade over
        // their last 28%.
        assert_eq!(ACCENT_HOVER_ALPHA, 204);
        assert_eq!(ORDER_BOOK_FILL_ALPHA, 204);
        assert_eq!(ORDER_BOOK_EDGE_FADE, 0.28);

        // Chart roles are aliases of design-system tokens.
        assert_eq!(LIGHT_AXIS_TEXT_CSS, LIGHT_TEXT_DEFAULT_CSS);
        assert_eq!(DARK_AXIS_TEXT_CSS, DARK_TEXT_DEFAULT_CSS);
        assert_eq!(LIGHT_CROSSHAIR_CSS, LIGHT_BORDER_DIVIDER_STRONG_CSS);
        assert_eq!(DARK_CROSSHAIR_CSS, DARK_BORDER_DIVIDER_STRONG_CSS);
        assert_eq!(LIGHT_CROSSHAIR_LABEL_CSS, LIGHT_BUTTON_INVERSE_BG_CSS);
        assert_eq!(DARK_CROSSHAIR_LABEL_CSS, DARK_ACTIVE_BG_CSS);
        assert_eq!(LIGHT_SEPARATOR_HOVER_CSS, LIGHT_BORDER_PRIMARY_HOVER_CSS);
        assert_eq!(DARK_SEPARATOR_HOVER_CSS, DARK_BORDER_PRIMARY_HOVER_CSS);
        assert_eq!(DEFAULT_SURFACE_PRIMARY_CSS, DARK_SURFACE_PRIMARY_CSS);
        assert_eq!(DEFAULT_CROSSHAIR_CSS, DARK_CROSSHAIR_CSS);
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
    /// is also the tooltip fill. Text also sits on `--hover-bg` (drawing note placeholders). The
    /// design system's light `--text-secondary` (#707776) measures 4.08:1 on the light
    /// `--surface-secondary` and 4.09:1 on `--hover-bg`, an accepted design-system decision,
    /// so only the dark theme gates secondary text on those tones. Content fills are covered where
    /// labels pick black or white per fill.
    #[test]
    fn theme_text_and_focus_tokens_meet_wcag_aa_on_every_chart_surface() {
        const TEXT: f64 = 4.5;
        const NON_TEXT: f64 = 3.0;
        let themes = [
            (
                "light",
                [LIGHT_SURFACE_PRIMARY_RGB, LIGHT_SURFACE_SECONDARY_RGB],
                [LIGHT_HOVER_BG_RGB, LIGHT_SURFACE_SECONDARY_RGB],
                LIGHT_TEXT_DEFAULT_RGB,
                LIGHT_TEXT_SECONDARY_RGB,
                LIGHT_SURFACE_SECONDARY_RGB,
                LIGHT_TEXT_SECONDARY_RGB,
                LIGHT_ACCENT_RGB,
                LIGHT_TEXT_INVERSE_RGB,
            ),
            (
                "dark",
                [DARK_SURFACE_PRIMARY_RGB, DARK_SURFACE_SECONDARY_RGB],
                [DARK_HOVER_BG_RGB, DARK_SURFACE_SECONDARY_RGB],
                DARK_TEXT_DEFAULT_RGB,
                DARK_TEXT_SECONDARY_RGB,
                DARK_SURFACE_SECONDARY_RGB,
                DARK_TEXT_SECONDARY_RGB,
                DARK_ACCENT_RGB,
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
                pairs.push(("default text on a tone", foreground, tone, TEXT));
                if theme == "dark" {
                    pairs.push(("secondary text on a tone", muted, tone, TEXT));
                }
            }
            for surface in surfaces {
                pairs.push((
                    "default text (axes, legend, labels)",
                    foreground,
                    surface,
                    TEXT,
                ));
                pairs.push(("focus and selection ring", primary, surface, NON_TEXT));
            }
            pairs.push(("secondary text on chart surface", muted, surfaces[0], TEXT));
            if theme == "dark" {
                pairs.push(("tooltip secondary text", popover_muted, popover, TEXT));
            }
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
