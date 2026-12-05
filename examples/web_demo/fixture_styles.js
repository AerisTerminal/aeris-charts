const THEMES = {
  light: {
    background: "#ffffff",
    text: "#191919",
    grid: "#D6DCDE",
  },
  dark: {
    background: "#131722",
    text: "#D1D4DC",
    grid: "#2B2B43",
  },
};

/** The reference library's default font stack. Parity fixtures pin it so cross-library and
 * native/browser comparisons never depend on the design system's default font. */
export const FIXTURE_FONT_FAMILY = "-apple-system, BlinkMacSystemFont, 'Trebuchet MS', Roboto, Ubuntu, sans-serif";

/** Return the explicit cross-library palette for a parity fixture. */
export function fixture_theme(name) {
  return THEMES[name] ?? THEMES.light;
}
