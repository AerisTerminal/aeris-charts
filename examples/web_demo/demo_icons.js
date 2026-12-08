import Activity01Icon from "./node_modules/@hugeicons/core-free-icons/dist/esm/Activity01Icon.js";
import Analytics01Icon from "./node_modules/@hugeicons/core-free-icons/dist/esm/Analytics01Icon.js";
import Cancel01Icon from "./node_modules/@hugeicons/core-free-icons/dist/esm/Cancel01Icon.js";
import ChartCandlestickIcon from "./node_modules/@hugeicons/core-free-icons/dist/esm/ChartCandlestickIcon.js";
import ChartHistogramIcon from "./node_modules/@hugeicons/core-free-icons/dist/esm/ChartHistogramIcon.js";
import GridViewIcon from "./node_modules/@hugeicons/core-free-icons/dist/esm/GridViewIcon.js";
import MagicWand01Icon from "./node_modules/@hugeicons/core-free-icons/dist/esm/MagicWand01Icon.js";
import MoreHorizontalIcon from "./node_modules/@hugeicons/core-free-icons/dist/esm/MoreHorizontalIcon.js";
import Moon02Icon from "./node_modules/@hugeicons/core-free-icons/dist/esm/Moon02Icon.js";
import NextIcon from "./node_modules/@hugeicons/core-free-icons/dist/esm/NextIcon.js";
import PaintBrush01Icon from "./node_modules/@hugeicons/core-free-icons/dist/esm/PaintBrush01Icon.js";
import PanelRightIcon from "./node_modules/@hugeicons/core-free-icons/dist/esm/PanelRightIcon.js";
import PauseIcon from "./node_modules/@hugeicons/core-free-icons/dist/esm/PauseIcon.js";
import PlayIcon from "./node_modules/@hugeicons/core-free-icons/dist/esm/PlayIcon.js";
import PreviousIcon from "./node_modules/@hugeicons/core-free-icons/dist/esm/PreviousIcon.js";
import Redo02Icon from "./node_modules/@hugeicons/core-free-icons/dist/esm/Redo02Icon.js";
import RefreshIcon from "./node_modules/@hugeicons/core-free-icons/dist/esm/RefreshIcon.js";
import Search01Icon from "./node_modules/@hugeicons/core-free-icons/dist/esm/Search01Icon.js";
import Settings02Icon from "./node_modules/@hugeicons/core-free-icons/dist/esm/Settings02Icon.js";
import Sun03Icon from "./node_modules/@hugeicons/core-free-icons/dist/esm/Sun03Icon.js";
import Undo02Icon from "./node_modules/@hugeicons/core-free-icons/dist/esm/Undo02Icon.js";

// Remix Icon 4.9.1 `scissors-fill`, the same outline the chart engine paints on the replay trim
// line (Remix Icon License v1.0, see NOTICE).
const REMIX_SCISSORS = [["path", { d: "M9.68347 7.55885L12 9.87538L18.3744 3.50102C19.1554 2.71997 20.4217 2.71997 21.2028 3.50102L21.9099 4.20812L9.68347 16.4346C9.88726 16.9145 10 17.4424 10 17.9967C10 20.2058 8.20914 21.9967 6 21.9967C3.79086 21.9967 2 20.2058 2 17.9967C2 15.7876 3.79086 13.9967 6 13.9967C6.55427 13.9967 7.08222 14.1094 7.56215 14.3132L9.87868 11.9967L7.56215 9.68017C7.08222 9.88397 6.55427 9.9967 6 9.9967C3.79086 9.9967 2 8.20584 2 5.9967C2 3.78756 3.79086 1.9967 6 1.9967C8.20914 1.9967 10 3.78756 10 5.9967C10 6.55098 9.88726 7.07892 9.68347 7.55885ZM6 7.9967C7.10457 7.9967 8 7.10127 8 5.9967C8 4.89213 7.10457 3.9967 6 3.9967C4.89543 3.9967 4 4.89213 4 5.9967C4 7.10127 4.89543 7.9967 6 7.9967ZM6 19.9967C7.10457 19.9967 8 19.1013 8 17.9967C8 16.8921 7.10457 15.9967 6 15.9967C4.89543 15.9967 4 16.8921 4 17.9967C4 19.1013 4.89543 19.9967 6 19.9967ZM15.5346 13.41L21.9099 19.7853L21.2028 20.4924C20.4217 21.2734 19.1554 21.2734 18.3744 20.4924L13.4133 15.5313L15.5346 13.41Z", fill: "currentColor" }]];

const icons = {
  activity: Activity01Icon,
  analysis: Analytics01Icon,
  candles: ChartCandlestickIcon,
  chart: ChartHistogramIcon,
  close: Cancel01Icon,
  draw: PaintBrush01Icon,
  grid: GridViewIcon,
  lab: MagicWand01Icon,
  moon: Moon02Icon,
  more: MoreHorizontalIcon,
  next: NextIcon,
  panel: PanelRightIcon,
  pause: PauseIcon,
  play: PlayIcon,
  previous: PreviousIcon,
  redo: Redo02Icon,
  refresh: RefreshIcon,
  scissors: REMIX_SCISSORS,
  search: Search01Icon,
  settings: Settings02Icon,
  sun: Sun03Icon,
  undo: Undo02Icon,
};

const namespace = "http://www.w3.org/2000/svg";

function render_icon(target, definition) {
  const svg = document.createElementNS(namespace, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("fill", "none");
  svg.setAttribute("aria-hidden", "true");
  for (const [tag, attributes] of definition) {
    const node = document.createElementNS(namespace, tag);
    for (const [name, value] of Object.entries(attributes)) {
      if (name === "key") continue;
      node.setAttribute(name.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`), String(value));
    }
    svg.appendChild(node);
  }
  target.replaceChildren(svg);
}

export function hydrate_icons(root = document) {
  for (const target of root.querySelectorAll("[data-icon]")) {
    const definition = icons[target.dataset.icon];
    if (definition !== undefined && target.childElementCount === 0) render_icon(target, definition);
  }
}

hydrate_icons();

const inspector = document.getElementById("inspector");
const backdrop = document.getElementById("mobile_backdrop");
const inspector_toggle = document.getElementById("inspector_toggle");
// Keep in step with the compact-layout media query in index.html.
const compact_layout = window.matchMedia("(max-width: 820px), (max-height: 500px) and (pointer: coarse)");
const more_toggle = document.getElementById("more_toggle");
const header_tools = document.getElementById("header_tools");
const control_jump = document.getElementById("control_jump");
const panel_buttons = [...document.querySelectorAll("#tool_rail [data-panel-target]")];
const panel_groups = [...document.querySelectorAll("#controls_strip [data-panel]")];
const panels = {
  indicators: "Add built-in studies and the volume histogram.",
  drawings: "Every drawing tool by category, then the style and position settings.",
  series: "Main series type, its colors, and its price line chrome.",
  lab: "Order-flow, trading, primitive, and plugin scenarios.",
  workspace: "Split the chart into independent charts.",
  appearance: "Theme, grid, crosshair, axes, watermark, and interaction.",
};

new ResizeObserver(([entry]) => {
  document.documentElement.style.setProperty("--demo-header-height", `${entry.target.getBoundingClientRect().height}px`);
}).observe(document.getElementById("bar"));

function set_more(open) {
  header_tools.dataset.open = String(open);
  more_toggle.setAttribute("aria-expanded", String(open));
}

function set_inspector(open) {
  if (open) set_more(false);
  inspector.dataset.open = String(open);
  document.getElementById("workspace").dataset.inspectorOpen = String(open);
  backdrop.dataset.open = String(open);
  inspector_toggle.setAttribute("aria-expanded", String(open));
  inspector.inert = !open;
  document.getElementById("chart_wrap").inert = open && compact_layout.matches;
}

inspector_toggle.setAttribute("aria-controls", "inspector");
inspector_toggle.addEventListener("click", () => {
  const open = inspector.dataset.open !== "true";
  set_inspector(open);
  if (open && compact_layout.matches) control_jump.focus();
});
backdrop.addEventListener("click", () => {
  set_inspector(false);
  inspector_toggle.focus();
});
set_inspector(!compact_layout.matches);
compact_layout.addEventListener("change", (event) => {
  set_more(false);
  set_inspector(!event.matches);
});

more_toggle.addEventListener("click", () => set_more(header_tools.dataset.open !== "true"));
document.addEventListener("pointerdown", (event) => {
  if (header_tools.dataset.open === "true" && !header_tools.contains(event.target) && !more_toggle.contains(event.target)) {
    set_more(false);
  }
});
// Starting replay on a compact screen hands the chart back, so the next tap picks the start bar
// instead of only dismissing the menu over it.
document.getElementById("replay_toggle").addEventListener("click", () => {
  if (!compact_layout.matches) return;
  set_more(false);
  set_inspector(false);
});
// Picking a drawing tool on a compact screen hands the chart back so the user can draw at once.
document.getElementById("drawings_group").addEventListener("click", (event) => {
  if (compact_layout.matches && event.target.closest("[data-tool]")) set_inspector(false);
});

// One panel at a time: each rail button shows only its own control groups.
function show_panel(name, { open = true } = {}) {
  if (!(name in panels)) return;
  if (open) set_inspector(true);
  for (const group of panel_groups) group.toggleAttribute("data-panel-hidden", group.dataset.panel !== name);
  control_jump.value = name;
  document.getElementById("panel_title").textContent = control_jump.selectedOptions[0].textContent;
  document.getElementById("panel_hint").textContent = panels[name];
  document.getElementById("controls_strip").scrollTop = 0;
  for (const peer of panel_buttons) peer.setAttribute("aria-current", String(peer.dataset.panelTarget === name));
}

control_jump.addEventListener("change", () => show_panel(control_jump.value));
for (const button of panel_buttons) {
  const label = document.createElement("span");
  label.textContent = button.getAttribute("aria-label");
  button.appendChild(label);
  button.addEventListener("click", () => {
    // On compact screens the current panel's button toggles the sheet closed.
    if (compact_layout.matches && inspector.dataset.open === "true" && button.getAttribute("aria-current") === "true") {
      set_inspector(false);
      return;
    }
    show_panel(button.dataset.panelTarget);
  });
}
const requested_panel = new URLSearchParams(location.search).get("panel");
show_panel(requested_panel in panels ? requested_panel : "indicators", { open: false });

document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && header_tools.dataset.open === "true") {
    set_more(false);
    more_toggle.focus();
    event.preventDefault();
    return;
  }
  if (event.key === "Escape" && compact_layout.matches && inspector.dataset.open === "true") {
    set_inspector(false);
    inspector_toggle.focus();
    event.preventDefault();
  }
});

const theme_toggle = document.getElementById("theme_toggle");

function sync_theme_button() {
  const dark = document.documentElement.dataset.theme !== "light";
  theme_toggle.setAttribute("aria-label", dark ? "Switch to light theme" : "Switch to dark theme");
}

theme_toggle.addEventListener("click", () => {
  const select = document.getElementById("theme_select");
  select.value = document.documentElement.dataset.theme === "light" ? "dark" : "light";
  select.dispatchEvent(new Event("change", { bubbles: true }));
});

new MutationObserver(sync_theme_button).observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
sync_theme_button();
