//! Simple RGBA8 color for draw lists.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color(pub u32); // 0xRRGGBBAA

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Color(((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | a as u32)
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self::rgba(r, g, b, 0xFF)
    }

    /// Parses "#RGB", "#RGBA", "#RRGGBB", or "#RRGGBBAA".
    pub fn from_hex(s: &str) -> Option<Self> {
        let s = s.strip_prefix('#')?;
        match s.len() {
            // shorthand: each nibble is doubled (#abc -> #aabbcc)
            3 | 4 => {
                let mut out: u32 = 0;
                for (i, c) in s.chars().enumerate() {
                    let n = c.to_digit(16)?;
                    let byte = n * 17; // 0xN -> 0xNN
                    out |= byte << (8 * (3 - i));
                }
                if s.len() == 3 {
                    out |= 0xFF; // opaque
                }
                Some(Color(out))
            }
            6 => {
                let v = u32::from_str_radix(s, 16).ok()?;
                Some(Color((v << 8) | 0xFF))
            }
            8 => u32::from_str_radix(s, 16).ok().map(Color),
            _ => None,
        }
    }

    /// Parses a CSS color string: the `transparent` keyword, hex
    /// (`#rgb`/`#rgba`/`#rrggbb`/`#rrggbbaa`), or the functional `rgb(r, g, b)` /
    /// `rgba(r, g, b, a)` forms (r/g/b are 0–255 integers, a is 0–1 float). Whitespace-tolerant;
    /// returns `None` for anything unrecognized (named colors, hsl, etc.).
    ///
    /// `transparent` is the canonical spelling for "no fill" — a candlestick body set to it is
    /// hollow, showing only its border and wick. Without it the keyword would fail to parse and
    /// silently fall back to the series' solid default.
    pub fn parse_css(s: &str) -> Option<Self> {
        let s = s.trim();
        if s.starts_with('#') {
            return Self::from_hex(s);
        }
        let lower = s.to_ascii_lowercase();
        if lower == "transparent" {
            return Some(Color::rgba(0, 0, 0, 0));
        }
        let inner = lower
            .strip_prefix("rgba(")
            .or_else(|| lower.strip_prefix("rgb("))?;
        let inner = inner.strip_suffix(')')?;
        let mut parts = inner.split(',').map(str::trim);
        let r: f64 = parts.next()?.parse().ok()?;
        let g: f64 = parts.next()?.parse().ok()?;
        let b: f64 = parts.next()?.parse().ok()?;
        let a: f64 = match parts.next() {
            Some(a) => a.parse().ok()?,
            None => 1.0,
        };
        if parts.next().is_some() {
            return None; // too many components
        }
        let clamp8 = |v: f64| v.round().clamp(0.0, 255.0) as u8;
        Some(Color::rgba(
            clamp8(r),
            clamp8(g),
            clamp8(b),
            clamp8(a * 255.0),
        ))
    }

    pub const fn r(&self) -> u8 {
        (self.0 >> 24) as u8
    }
    pub const fn g(&self) -> u8 {
        (self.0 >> 16) as u8
    }
    pub const fn b(&self) -> u8 {
        (self.0 >> 8) as u8
    }
    pub const fn a(&self) -> u8 {
        self.0 as u8
    }

    /// Grayscale brightness, 0..255, with the reference's `rgbaToGrayscale` weights. Green
    /// weighs more than in Rec. 601, so saturated greens, cyans and light blues read as light.
    pub fn luminance(&self) -> f64 {
        0.199 * self.r() as f64 + 0.687 * self.g() as f64 + 0.114 * self.b() as f64
    }

    /// Contrast text color for a label on this background — black on light, white on dark.
    /// The reference's `generateContrastColors` rule picks the ink, so saturated greens and reds
    /// keep their white text. Where that ink would fall below [`Self::MIN_LABEL_CONTRAST`]
    /// against this fill (white on orange or amber), the other ink is used. Alpha is ignored;
    /// translucent fills go through [`Self::contrast_text_over`].
    pub fn contrast_text(&self) -> Color {
        const BLACK: Color = Color::rgb(0, 0, 0);
        const WHITE: Color = Color::rgb(0xFF, 0xFF, 0xFF);
        // One luminance evaluation yields both ratios: white is 1.05/(L+.05), black (L+.05)/.05.
        let shade = self.relative_luminance() + 0.05;
        let (on_white, on_black) = (1.05 / shade, shade / 0.05);
        let (ink, ratio, other, other_ratio) = if self.luminance() > 160.0 {
            (BLACK, on_black, WHITE, on_white)
        } else {
            (WHITE, on_white, BLACK, on_black)
        };
        if ratio < Self::MIN_LABEL_CONTRAST && other_ratio > ratio {
            other
        } else {
            ink
        }
    }

    /// Lowest WCAG ratio [`Self::contrast_text`] accepts before switching ink: the WCAG 2
    /// threshold for large text and user-interface components.
    pub const MIN_LABEL_CONTRAST: f64 = 3.0;

    /// Secondary text (such as a countdown under a price) in this ink dimmed to `alpha` over an
    /// opaque `fill`. The alpha rises in steps only as far as needed for the composited ink to
    /// keep [`Self::MIN_LABEL_CONTRAST`] against the fill; an ink that cannot reach it even
    /// when opaque is returned opaque.
    pub fn secondary_ink_over(&self, fill: Color, alpha: u8) -> Color {
        let mut alpha = alpha;
        loop {
            let ink = Color::rgba(self.r(), self.g(), self.b(), alpha);
            if alpha == u8::MAX
                || ink.composite_over(fill).contrast_ratio(fill) >= Self::MIN_LABEL_CONTRAST
            {
                return ink;
            }
            alpha = alpha.saturating_add(0x10);
        }
    }

    /// WCAG 2 relative luminance of this RGB (alpha ignored), from linearized sRGB channels.
    pub fn relative_luminance(&self) -> f64 {
        let linear = |channel: u8| {
            let srgb = channel as f64 / 255.0;
            if srgb <= 0.04045 {
                srgb / 12.92
            } else {
                ((srgb + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(self.r()) + 0.7152 * linear(self.g()) + 0.0722 * linear(self.b())
    }

    /// WCAG 2 contrast ratio (1..=21) between two opaque RGB colors; alpha is ignored, so
    /// callers composite translucent colors over their painted surface first.
    pub fn contrast_ratio(&self, other: Color) -> f64 {
        let (a, b) = (self.relative_luminance(), other.relative_luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// This color source-over an opaque surface, as the opaque color a viewer sees.
    pub fn composite_over(&self, surface: Color) -> Color {
        let alpha = self.a() as u32;
        let inverse = u8::MAX as u32 - alpha;
        let blend = |foreground: u8, background: u8| {
            ((foreground as u32 * alpha + background as u32 * inverse + 127) / 255) as u8
        };
        Color::rgb(
            blend(self.r(), surface.r()),
            blend(self.g(), surface.g()),
            blend(self.b(), surface.b()),
        )
    }

    /// Choose opaque black or white by the larger WCAG contrast ratio against this RGB.
    /// sRGB channels are linearized before relative luminance is computed. Callers resolve
    /// alpha against the painted surface first; this method treats RGB as opaque.
    pub fn contrast_srgb(&self) -> Color {
        // (L+.05)/.05 >= 1.05/(L+.05) exactly when L >= sqrt(.0525)-.05.
        if self.relative_luminance() >= 0.179128784747792 {
            Color::rgb(0, 0, 0)
        } else {
            Color::rgb(255, 255, 255)
        }
    }

    /// Contrast text after compositing this color over an opaque surface. Opaque label colors
    /// take the existing fast path; translucent labels follow the color users actually see.
    pub fn contrast_text_over(&self, surface: Color) -> Color {
        if self.a() == u8::MAX {
            return self.contrast_text();
        }
        self.composite_over(surface).contrast_text()
    }

    /// WCAG black-or-white text for a label painted on this fill after compositing it over an
    /// opaque surface. Either choice reaches at least 4.58:1, so labels on arbitrary fills
    /// always meet the AA normal-text threshold.
    pub fn contrast_srgb_over(&self, surface: Color) -> Color {
        self.composite_over(surface).contrast_srgb()
    }

    /// Same hue at full opacity: RGB preserved, alpha forced to 0xFF. Used for the last-value
    /// cluster's chip backgrounds (title/price/countdown), which follow the series color but
    /// must never turn translucent when that color carries alpha (industry-standard).
    pub fn solid(&self) -> Color {
        Color::rgba(self.r(), self.g(), self.b(), 0xFF)
    }

    /// Darker shade of this color: every sRGB channel scaled by `factor` (clamped to 0..=1),
    /// alpha preserved. Used for the title chip of the last-value label cluster, which renders
    /// in a darker shade of the label color (industry-standard).
    pub fn darken(&self, factor: f64) -> Color {
        let f = factor.clamp(0.0, 1.0);
        Color::rgba(
            (self.r() as f64 * f).round() as u8,
            (self.g() as f64 * f).round() as u8,
            (self.b() as f64 * f).round() as u8,
            self.a(),
        )
    }

    /// Lighter shade of this color: every sRGB channel blended toward white by `factor`
    /// (clamped to 0..=1), alpha preserved. Used for the selected series' axis-chip accent,
    /// which must read as the same hue one step brighter.
    pub fn lighten(&self, factor: f64) -> Color {
        let f = factor.clamp(0.0, 1.0);
        let mix = |c: u8| (c as f64 + (255.0 - c as f64) * f).round() as u8;
        Color::rgba(mix(self.r()), mix(self.g()), mix(self.b()), self.a())
    }

    /// CSS `#rrggbb` string (ignores alpha).
    pub fn to_hex(&self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r(), self.g(), self.b())
    }

    /// CSS color string that preserves alpha: `#rrggbb` when opaque, the functional
    /// `rgba(r, g, b, a)` form otherwise (unlike `to_hex`, which always drops alpha).
    /// Round-trips through [`Color::parse_css`].
    pub fn to_css(&self) -> String {
        if self.a() == 0xFF {
            self.to_hex()
        } else {
            format!(
                "rgba({},{},{},{})",
                self.r(),
                self.g(),
                self.b(),
                self.a() as f64 / 255.0
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parsing() {
        assert_eq!(
            Color::from_hex("#089981"),
            Some(Color::rgb(0x08, 0x99, 0x81))
        );
        assert_eq!(
            Color::from_hex("#08998180"),
            Some(Color::rgba(0x08, 0x99, 0x81, 0x80))
        );
        assert_eq!(Color::from_hex("oops"), None);
    }

    #[test]
    fn transparent_keyword_is_a_zero_alpha_color() {
        // The canonical "no fill" spelling: a candlestick body set to it paints nothing, leaving
        // the border and wick — a hollow candle. Case- and whitespace-tolerant like the rest.
        assert_eq!(
            Color::parse_css("transparent"),
            Some(Color::rgba(0, 0, 0, 0))
        );
        assert_eq!(
            Color::parse_css("  Transparent "),
            Some(Color::rgba(0, 0, 0, 0))
        );
        assert_eq!(Color::parse_css("transparent").unwrap().a(), 0);
        // Equivalent to the two spellings that already worked.
        assert_eq!(
            Color::parse_css("transparent"),
            Color::parse_css("rgba(0,0,0,0)")
        );
        assert_eq!(
            Color::parse_css("transparent"),
            Color::parse_css("#00000000")
        );
        // Still not a general named-color table.
        assert_eq!(Color::parse_css("rebeccapurple"), None);
    }

    #[test]
    fn hex_shorthand() {
        assert_eq!(Color::from_hex("#abc"), Some(Color::rgb(0xaa, 0xbb, 0xcc)));
        assert_eq!(Color::from_hex("#f00"), Some(Color::rgb(0xff, 0x00, 0x00)));
        // #RGBA -> alpha nibble doubled
        assert_eq!(
            Color::from_hex("#0f08"),
            Some(Color::rgba(0x00, 0xff, 0x00, 0x88))
        );
    }

    #[test]
    fn css_functional_parsing() {
        assert_eq!(
            Color::parse_css("rgb(38, 166, 154)"),
            Some(Color::rgb(0x26, 0xa6, 0x9a))
        );
        assert_eq!(
            Color::parse_css("rgba(38,166,154,1)"),
            Some(Color::rgb(0x26, 0xa6, 0x9a))
        );
        // half alpha rounds to 128
        assert_eq!(
            Color::parse_css("rgba(0, 0, 0, 0.5)"),
            Some(Color::rgba(0, 0, 0, 128))
        );
        // hex still works through parse_css
        assert_eq!(
            Color::parse_css("  #FFFFFF "),
            Some(Color::rgb(0xff, 0xff, 0xff))
        );
        // unsupported forms
        assert_eq!(Color::parse_css("red"), None);
        assert_eq!(Color::parse_css("rgb(1,2)"), None);
        assert_eq!(Color::parse_css("rgb(1,2,3,4,5)"), None);
    }

    #[test]
    fn contrast_and_hex() {
        // reference teal -> black text (white reads just under 3:1); light gray -> black text
        assert_eq!(
            Color::rgb(0x26, 0xa6, 0x9a).contrast_text(),
            Color::rgb(0, 0, 0)
        );
        assert_eq!(
            Color::rgb(0xe0, 0xe3, 0xeb).contrast_text(),
            Color::rgb(0, 0, 0)
        );
        assert_eq!(Color::rgb(0x08, 0x99, 0x81).to_hex(), "#089981");
    }

    #[test]
    fn contrast_text_reads_saturated_light_colors_as_light() {
        let black = Color::rgb(0, 0, 0);
        let white = Color::rgb(255, 255, 255);
        for (color, expected) in [
            (Color::rgb(0x05, 0xff, 0x00), black),
            (Color::rgb(0x45, 0xb8, 0xf2), black),
            (Color::rgb(0xff, 0xab, 0x00), black),
            (Color::rgb(0x33, 0x5c, 0xff), white),
            (Color::rgb(0x26, 0xa6, 0x9a), black), // white is 2.999:1
            (Color::rgb(0xef, 0x53, 0x50), white),
            (Color::rgb(0x08, 0x99, 0x81), white),
            (Color::rgb(0xf2, 0x36, 0x45), white),
        ] {
            assert_eq!(color.contrast_text(), expected, "{}", color.to_hex());
        }
    }

    #[test]
    fn contrast_text_switches_ink_that_would_fall_below_three_to_one() {
        let black = Color::rgb(0, 0, 0);
        let white = Color::rgb(255, 255, 255);
        // The reference rule picks white on these, which reads at 2.0:1 to 2.8:1.
        for color in [
            Color::rgb(0xff, 0x98, 0x00),
            Color::rgb(0xff, 0x6d, 0x00),
            Color::rgb(0xf5, 0x7c, 0x00),
        ] {
            assert!(white.contrast_ratio(color) < 3.0, "{}", color.to_hex());
            assert_eq!(color.contrast_text(), black, "{}", color.to_hex());
        }
        // Bright, mid and dark fills from the verification palette: every chosen ink keeps
        // at least 3:1; saturated TradingView-style greens and reds keep their white text.
        for (color, expected) in [
            (Color::rgb(0xff, 0xff, 0x00), black),
            (Color::rgb(0x00, 0xf0, 0xff), black),
            (Color::rgb(0xff, 0xff, 0xff), black),
            (Color::rgb(0xf4, 0x8f, 0xb1), black),
            (Color::rgb(0x64, 0xb5, 0xf6), black),
            // Aeris default up and down fills.
            (Color::rgb(0x55, 0xb8, 0x91), black),
            (Color::rgb(0xb9, 0x5d, 0x6f), white),
            (Color::rgb(0x1e, 0x3a, 0x8a), white),
            (Color::rgb(0x11, 0x11, 0x11), white),
            (Color::rgb(0x08, 0x99, 0x81), white),
            (Color::rgb(0xf2, 0x36, 0x45), white),
            (Color::rgb(0x29, 0x62, 0xff), white),
        ] {
            let ink = color.contrast_text();
            assert_eq!(ink, expected, "{}", color.to_hex());
            assert!(ink.contrast_ratio(color) >= 3.0, "{}", color.to_hex());
        }
        // Translucent fills choose against what is painted.
        let pink = Color::rgba(0xff, 0x40, 0x81, 0x80);
        for surface in [Color::rgb(0x13, 0x17, 0x22), Color::rgb(0xff, 0xff, 0xff)] {
            let painted = pink.composite_over(surface);
            let ink = pink.contrast_text_over(surface);
            assert!(ink.contrast_ratio(painted) >= 3.0, "{}", surface.to_hex());
        }
    }

    #[test]
    fn secondary_ink_dims_only_while_it_stays_legible() {
        let white = Color::rgb(255, 255, 255);
        let navy = Color::rgb(0x1e, 0x3a, 0x8a);
        assert_eq!(white.secondary_ink_over(navy, 0xb3).a(), 0xb3);
        for fill in [Color::rgb(0x08, 0x99, 0x81), Color::rgb(0xf2, 0x36, 0x45)] {
            let ink = fill.contrast_text().secondary_ink_over(fill, 0xb3);
            assert!(ink.a() > 0xb3, "{}", fill.to_hex());
            assert!(
                ink.composite_over(fill).contrast_ratio(fill) >= 3.0,
                "{}",
                fill.to_hex()
            );
        }
        // An ink that cannot reach 3:1 even opaque ends opaque instead of looping.
        let gray = Color::rgb(0x80, 0x80, 0x80);
        assert_eq!(
            gray.secondary_ink_over(Color::rgb(0x88, 0x88, 0x88), 0xb3)
                .a(),
            0xff
        );
    }

    #[test]
    fn translucent_contrast_uses_the_composited_surface() {
        let translucent_white = Color::rgba(255, 255, 255, 64);
        assert_eq!(
            translucent_white.contrast_text_over(Color::rgb(0, 0, 0)),
            Color::rgb(255, 255, 255)
        );
        assert_eq!(
            translucent_white.contrast_text_over(Color::rgb(255, 255, 255)),
            Color::rgb(0, 0, 0)
        );
    }

    #[test]
    fn srgb_contrast_linearizes_saturated_colors_and_switches_at_equal_ratios() {
        let black = Color::rgb(0, 0, 0);
        let white = Color::rgb(255, 255, 255);
        for (color, expected) in [
            (black, white),
            (white, black),
            (Color::rgb(255, 0, 0), black),
            (Color::rgb(0, 255, 0), black),
            (Color::rgb(0, 0, 255), white),
            (Color::rgb(117, 117, 117), white),
            (Color::rgb(118, 118, 118), black),
        ] {
            assert_eq!(color.contrast_srgb(), expected);
        }
    }

    #[test]
    fn wcag_contrast_ratio_matches_reference_values() {
        let black = Color::rgb(0, 0, 0);
        let white = Color::rgb(255, 255, 255);
        assert!((black.contrast_ratio(white) - 21.0).abs() < 1e-9);
        assert!((white.contrast_ratio(white) - 1.0).abs() < 1e-12);
        // #767676 is the lightest gray that reaches 4.5:1 on white.
        let gray = Color::rgb(0x76, 0x76, 0x76);
        assert!(gray.contrast_ratio(white) >= 4.5);
        assert!(Color::rgb(0x77, 0x77, 0x77).contrast_ratio(white) < 4.5);
        assert_eq!(gray.contrast_ratio(white), white.contrast_ratio(gray));
    }

    #[test]
    fn srgb_label_ink_over_any_fill_reaches_aa() {
        let surfaces = [Color::rgb(0xff, 0xff, 0xff), Color::rgb(0x17, 0x17, 0x17)];
        for surface in surfaces {
            for r in (0..=255).step_by(17) {
                for g in (0..=255).step_by(17) {
                    for b in (0..=255).step_by(51) {
                        for a in [0x40, 0x80, 0xff] {
                            let fill = Color::rgba(r as u8, g as u8, b as u8, a);
                            let ink = fill.contrast_srgb_over(surface);
                            let ratio = ink.contrast_ratio(fill.composite_over(surface));
                            assert!(
                                ratio >= 4.58,
                                "{} over {}: {ratio}",
                                fill.to_css(),
                                surface.to_hex()
                            );
                        }
                    }
                }
            }
        }
        // The reference luminance rule picks white on this catalog blue (3.32:1); WCAG picks black.
        let blue = Color::rgb(0x4c, 0x8b, 0xf5);
        assert_eq!(blue.contrast_text(), Color::rgb(255, 255, 255));
        assert_eq!(blue.contrast_srgb_over(surfaces[1]), Color::rgb(0, 0, 0));
    }

    #[test]
    fn solid_forces_full_opacity_keeping_hue() {
        assert_eq!(
            Color::rgba(0x26, 0xa6, 0x9a, 0x80).solid(),
            Color::rgb(0x26, 0xa6, 0x9a)
        );
        // Already-opaque colors pass through unchanged.
        assert_eq!(Color::rgb(10, 20, 30).solid(), Color::rgb(10, 20, 30));
    }

    #[test]
    fn darken_scales_channels_and_preserves_alpha() {
        assert_eq!(
            Color::rgb(0xef, 0x53, 0x50).darken(0.72),
            Color::rgb(172, 60, 58)
        );
        // Alpha passes through untouched; the factor clamps to 0..=1.
        assert_eq!(
            Color::rgba(100, 200, 50, 0x80).darken(0.5),
            Color::rgba(50, 100, 25, 0x80)
        );
        assert_eq!(Color::rgb(10, 20, 30).darken(2.0), Color::rgb(10, 20, 30));
        assert_eq!(Color::rgb(10, 20, 30).darken(-1.0), Color::rgb(0, 0, 0));
    }

    #[test]
    fn to_css_preserves_alpha_and_round_trips() {
        // Opaque colors stay in the compact hex form.
        assert_eq!(Color::rgb(0x08, 0x99, 0x81).to_css(), "#089981");
        // Any alpha < 1 switches to the functional form with a 0..1 alpha.
        let translucent = Color::rgba(0x26, 0xa6, 0x9a, 0x80);
        assert_eq!(translucent.to_css(), "rgba(38,166,154,0.5019607843137255)");
        // Every possible alpha byte survives the string round trip exactly.
        for a in [0u8, 1, 0x80, 0xFE, 0xFF] {
            let c = Color::rgba(10, 20, 30, a);
            assert_eq!(Color::parse_css(&c.to_css()), Some(c));
        }
    }
}
