import { useTheme } from "@emotion/react";

/**
 * Chat's content palette: the colours a reply carries — charts, diagrams and
 * highlighted code. The chrome stays halo (greys + one accent, `themes.ts`);
 * content needs hues to tell things apart, so it gets its own set here.
 *
 * Every hue is a Sanzo Wada colour (colorcombinations.org, CC BY 4.0) stepped
 * in OKLCH lightness for each mode, hue held. The first three series slots are
 * Wada plate 267 — Benzol Green, Yellow Orange (halo's accent sits beside it)
 * and Blue. Validated with the dataviz skill's `validate_palette.js`:
 *
 * - series, adjacent pairs, both modes: CVD ΔE ≥ 12.2, normal-vision ΔE ≥ 19.1,
 *   all ≥ 3:1 on bg-main, the surface charts and diagrams sit on (light-mode
 *   orange and ochre fall to 2.9:1 on bg-light).
 * - series slots 1–3, all pairs: CVD ΔE ≥ 13.0, normal-vision ΔE ≥ 15.0. Charts
 *   where any two marks can touch (scatter, pie) stop at three series before
 *   folding the rest into "other".
 * - syntax inks: ≥ 5:1 (light) and ≥ 7:1 (dark) on the code fence.
 *
 * Re-run the validator when a value here moves.
 */
export type ContentPalette = {
  /** Categorical series, fixed order; assign in sequence, never cycle. */
  series: readonly string[];
  /** Text on a series fill: white or near-black by the fill's luminance. */
  seriesInk: readonly string[];
  syntax: {
    keyword: string;
    title: string;
    type: string;
    string: string;
    number: string;
    attr: string;
    tag: string;
    comment: string;
    additionBg: string;
    deletionBg: string;
  };
};

const W = "#ffffff";
const K = "#1a1a1a";

const light: ContentPalette = {
  series: ["#0c958c", "#db7e02", "#056eb7", "#367937", "#6753a4", "#ab313b", "#b98e06", "#b73f74"],
  seriesInk: [K, K, W, W, W, W, K, W],
  syntax: {
    keyword: "#7360b2",
    title: "#036fb9",
    type: "#027971",
    string: "#437742",
    number: "#886805",
    attr: "#b84075",
    tag: "#bc4149",
    comment: "#6f6f6f",
    additionBg: "rgba(67, 119, 66, 0.12)",
    deletionBg: "rgba(188, 65, 73, 0.12)",
  },
};

const dark: ContentPalette = {
  series: ["#06b3a7", "#e38305", "#0b72bd", "#50924f", "#8370c4", "#cd5157", "#c49711", "#c84e82"],
  seriesInk: [K, K, W, K, K, W, K, W],
  syntax: {
    keyword: "#ac9af2",
    title: "#55acfb",
    type: "#40b8ae",
    string: "#7fb57c",
    number: "#cda124",
    attr: "#fc7eb0",
    tag: "#fe8182",
    comment: "#9c9c9c",
    additionBg: "rgba(127, 181, 124, 0.15)",
    deletionBg: "rgba(254, 129, 130, 0.15)",
  },
};

export const contentPalette = (mode: string): ContentPalette => (mode === "dark" ? dark : light);

export const usePalette = (): ContentPalette => contentPalette(useTheme().mode);
