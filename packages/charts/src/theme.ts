/**
 * Aeris's public theme mapping.
 *
 * The core crate's `style_tokens.json` is the backend-consumed projection of the complete design
 * system in `CSS.md` and `aeris_charts.css`. The Rust engine compiles its opaque colors and shared
 * radii into defaults, so WebGPU, Canvas2D, GPUI, and the TypeScript package cannot drift while
 * host-only CSS stays out of Rust.
 */

import type { chart_options, deep_partial } from "./types.js";
import style_tokens from "../../../crates/aeris_charts_core/style_tokens.json";

/**
 * One theme's chart palette, named after the `CSS.md` design-system tokens.
 */
export interface chart_theme {
  /** Chart pane background (`--surface-primary`). */
  surface_primary: string;
  /** Raised surface: popovers and floating cards (`--surface-secondary`). */
  surface_secondary: string;
  /** Primary UI & chart text: axes, prices, values, and labels (`--text-primary`). */
  text_primary: string;
  text_secondary: string;
  text_inverse: string;
  primary: string;
  primary_active: string;
  hover_bg: string;
  active_bg: string;
  /** Primary borders, pane separators, and grid hairlines (`--border-primary`). */
  border_primary: string;
  /** Hover border and crosshair lines (`--border-primary-hover`). */
  border_primary_hover: string;
  border_secondary: string;
  ring_primary: string;
  /** Crosshair label fill: `--button-inverse-bg` in light, `--active-bg` in dark. */
  crosshair_label: string;
  /** Rising candles, bars, lines, and volume (`--positive`). */
  positive: string;
  /** Falling candles, bars, lines, and volume (`--negative`). */
  negative: string;
}

type theme_tokens = typeof style_tokens.light;

function palette_from(tokens: theme_tokens, crosshair_label: string): chart_theme {
  return {
    surface_primary: tokens.surface_primary,
    surface_secondary: tokens.surface_secondary,
    text_primary: tokens.text_primary,
    text_secondary: tokens.text_secondary,
    text_inverse: tokens.text_inverse,
    primary: tokens.primary,
    primary_active: tokens.primary_active,
    hover_bg: tokens.hover_bg,
    active_bg: tokens.active_bg,
    border_primary: tokens.border_primary,
    border_primary_hover: tokens.border_primary_hover,
    border_secondary: tokens.border_secondary,
    ring_primary: tokens.ring_primary,
    crosshair_label,
    positive: tokens.positive,
    negative: tokens.negative,
  };
}

export const light_theme: chart_theme = palette_from(style_tokens.light, style_tokens.light.button_inverse_bg);

export const dark_theme: chart_theme = palette_from(style_tokens.dark, style_tokens.dark.active_bg);

export type theme_name = "light" | "dark";

export const default_theme_name = style_tokens.default_theme as theme_name;

export function theme_palette(name: theme_name): chart_theme {
  return name === "dark" ? dark_theme : light_theme;
}

/**
 * Floating-layer (popover) colors: a `--surface-secondary` fill inside a `--border-secondary`
 * edge, with `--text-primary` and `--text-secondary` text.
 */
export interface popover_palette {
  surface_secondary: string;
  border_secondary: string;
  text_primary: string;
  text_secondary: string;
}

function popover_tokens(tokens: theme_tokens): popover_palette {
  return {
    surface_secondary: tokens.surface_secondary,
    border_secondary: tokens.border_secondary,
    text_primary: tokens.text_primary,
    text_secondary: tokens.text_secondary,
  };
}

const light_popover = popover_tokens(style_tokens.light);
const dark_popover = popover_tokens(style_tokens.dark);

export function popover_palette(name: theme_name): popover_palette {
  return name === "dark" ? dark_popover : light_popover;
}

/**
 * Map a theme (name or explicit palette) onto the chart-options tree. Named themes retain their
 * package-level identity so `chart.apply_options(theme_options(name))` remains compatible with
 * `reset_style_to_defaults()`. Passing an explicit palette is style-only because it has no
 * canonical light/dark identity to retain.
 */
export function theme_options(theme: theme_name | chart_theme): deep_partial<chart_options> {
  const palette = typeof theme === "string" ? theme_palette(theme) : theme;
  return {
    ...(typeof theme === "string" ? { theme } : {}),
    layout: {
      background: { type: "solid", color: palette.surface_primary },
      textColor: palette.text_primary,
      mutedTextColor: palette.text_secondary,
      bullishColor: palette.positive,
      bearishColor: palette.negative,
      panes: {
        separatorColor: palette.border_primary,
        separatorHoverColor: palette.border_primary_hover,
      },
    },
    leftPriceScale: { borderColor: palette.border_primary, textColor: palette.text_primary },
    rightPriceScale: { borderColor: palette.border_primary, textColor: palette.text_primary },
    timeScale: { borderColor: palette.border_primary },
    grid: {
      vertLines: { color: palette.border_primary },
      horzLines: { color: palette.border_primary },
    },
    crosshair: {
      vertLine: { color: palette.border_primary_hover, labelBackgroundColor: palette.crosshair_label },
      horzLine: { color: palette.border_primary_hover, labelBackgroundColor: palette.crosshair_label },
    },
  };
}
