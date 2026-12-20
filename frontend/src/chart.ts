/**
 * The ```chart fence: a line, area or bar chart the model writes as JSON.
 *
 *   { "type": "line", "title": "…",
 *     "x": { "label": "…", "values": ["2019", "2020"] },
 *     "y": { "label": "…", "unit": "°C" },
 *     "series": [{ "name": "…", "values": [1.2, 3.4] }] }
 *
 * "y" may also be a list of two axes, the second drawn on the right, with
 * `"axis": 1` on the series that read against it. An axis can fix its ends
 * (`min`, `max`), the value bars and areas grow from (`origin`), and mark a
 * scale cut short of that origin (`break`). Two scales on one plot are a
 * deliberate deviation from the dataviz skill: whoever sets them decides where
 * the lines cross, so the request sets them and the chart draws them as given.
 *
 * Otherwise drawn to the dataviz skill's specs: 2px lines, bars ≤ 24px with a
 * 4px rounded data-end and a 2px gap, a legend only for two or more series, one
 * tooltip listing every series at the hovered x, and a table view so no value
 * hides behind hover. Colours come from the content palette in fixed order.
 */

export type ChartType = "line" | "area" | "bar";
export type XValue = string | number;
export type Axis = {
  label?: string;
  unit?: string;
  min?: number;
  max?: number;
  origin: number;
  broken: boolean;
};
export type Series = { name: string; values: (number | null)[]; axis: 0 | 1 };
export type ChartSpec = {
  type: ChartType;
  title?: string;
  xLabel?: string;
  xs: XValue[];
  /** One axis, or two: left then right. */
  axes: Axis[];
  series: Series[];
};

type Raw = Record<string, unknown>;
const isObj = (v: unknown): v is Raw => typeof v === "object" && v !== null && !Array.isArray(v);
const num = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? v : undefined);
const str = (v: unknown) => (typeof v === "string" && v.trim() ? v.trim() : undefined);

const parseAxis = (raw: unknown): Axis => {
  const a = isObj(raw) ? raw : {};
  let min = num(a.min);
  let max = num(a.max);
  if (min !== undefined && max !== undefined && min >= max) {
    min = undefined;
    max = undefined;
  }
  return {
    label: str(a.label),
    unit: str(a.unit),
    min,
    max,
    origin: num(a.origin) ?? num(a.origo) ?? num(a.baseline) ?? 0,
    broken: a.break === true || a.broken === true,
  };
};

const axisOf = (v: unknown): 0 | 1 => (v === 1 || v === "1" || v === "right" || v === "y2" ? 1 : 0);

/** Parse a fence body. `null` while the JSON is incomplete (mid-stream);
 *  a string when it parsed but isn't a chart. Tolerates the near-misses
 *  local models write: `labels` for x values, `data` for series values. */
export const parseChart = (source: string): ChartSpec | string | null => {
  let raw: unknown;
  try {
    raw = JSON.parse(source);
  } catch {
    return null;
  }
  if (!isObj(raw)) return "expected a JSON object";
  const rawType = str(raw.type)?.toLowerCase();
  const type: ChartType =
    rawType === "bar" || rawType === "column" ? "bar" : rawType === "area" ? "area" : "line";
  const x = isObj(raw.x) ? raw.x : {};
  if (!Array.isArray(raw.series) || raw.series.length === 0) return "no series";
  const series: Series[] = raw.series.filter(isObj).map((s, i) => {
    const values = Array.isArray(s.values) ? s.values : Array.isArray(s.data) ? s.data : [];
    return {
      name: str(s.name) ?? `series ${i + 1}`,
      values: values.map((v) => (typeof v === "number" && Number.isFinite(v) ? v : null)),
      axis: axisOf(s.axis),
    };
  });
  if (series.every((s) => s.values.every((v) => v === null))) return "no numeric values";
  const rawXs = Array.isArray(x.values) ? x.values : Array.isArray(raw.labels) ? raw.labels : null;
  const n = rawXs ? rawXs.length : Math.max(...series.map((s) => s.values.length));
  const xs: XValue[] = rawXs
    ? rawXs.map((v) => (typeof v === "number" ? v : String(v)))
    : Array.from({ length: n }, (_, i) => i + 1);
  for (const s of series) {
    s.values = Array.from({ length: n }, (_, i) => s.values[i] ?? null);
  }

  // A second axis exists only while some series reads against it; a lone
  // second axis takes the left.
  const [first, second] = Array.isArray(raw.y) ? raw.y : [raw.y, raw.y2];
  let axes = [parseAxis(first)];
  const onSecond = series.filter((s) => s.axis === 1).length;
  if (isObj(second) && onSecond === series.length) axes = [parseAxis(second)];
  else if (isObj(second) && onSecond > 0) axes.push(parseAxis(second));
  if (axes.length === 1) for (const s of series) s.axis = 0;

  return { type, title: str(raw.title), xLabel: str(x.label), xs, axes, series };
};

/** An axis' domain and ticks: the request's own ends where it gave them,
 *  rounded out from the data elsewhere. Bars keep their origin in view. */
export const axisDomain = (axis: Axis, values: number[], bars: boolean) => {
  let lo = values.length ? Math.min(...values) : 0;
  let hi = values.length ? Math.max(...values) : 1;
  if (bars) {
    lo = Math.min(axis.origin, lo);
    hi = Math.max(axis.origin, hi);
  }
  let from = axis.min ?? lo;
  let to = axis.max ?? hi;
  if (from > to) [from, to] = [lo, hi];
  const nice = niceTicks(from, to);
  const min = axis.min !== undefined && axis.min < nice.hi ? axis.min : nice.lo;
  const max = axis.max !== undefined && axis.max > min ? axis.max : nice.hi;
  const eps = (max - min) * 1e-9;
  return { lo: min, hi: max, ticks: nice.ticks.filter((t) => t >= min - eps && t <= max + eps) };
};

export const niceTicks = (min: number, max: number, count = 5) => {
  let lo = min;
  let hi = max;
  if (lo === hi) {
    const pad = Math.abs(lo) * 0.1 || 1;
    lo -= pad;
    hi += pad;
  }
  const raw = (hi - lo) / count;
  const mag = 10 ** Math.floor(Math.log10(raw));
  const norm = raw / mag;
  const step = (norm >= 7.5 ? 10 : norm >= 3.5 ? 5 : norm >= 1.5 ? 2 : 1) * mag;
  // Rounded to the step's own precision, so 0.1 + 0.2 lands on 0.3 and -0 on 0.
  const digits = Math.max(0, -Math.floor(Math.log10(step)));
  const round = (v: number) => Number(v.toFixed(digits)) || 0;
  const start = round(Math.floor(lo / step) * step);
  const end = round(Math.ceil(hi / step) * step);
  const ticks: number[] = [];
  for (let i = 0; start + i * step <= end + step / 2; i++) ticks.push(round(start + i * step));
  return { lo: start, hi: end, ticks };
};

export const formatter = (compact: boolean) =>
  new Intl.NumberFormat(
    undefined,
    compact ? { notation: "compact", maximumFractionDigits: 1 } : { maximumFractionDigits: 2 },
  );
const fullFormat = formatter(false);
export const withUnit = (v: number, unit?: string) =>
  unit ? `${fullFormat.format(v)}${/^[%°]/.test(unit) ? "" : " "}${unit}` : fullFormat.format(v);
export const xText = (v: XValue) => (typeof v === "number" ? fullFormat.format(v) : v);

/** Bar path with a rounded data-end and a square baseline. */
export const barPath = (x: number, w: number, base: number, end: number) => {
  const h = Math.abs(base - end);
  const r = Math.min(4, w / 2, h);
  if (end <= base) {
    return `M${x},${base}V${end + r}A${r},${r} 0 0 1 ${x + r},${end}H${x + w - r}A${r},${r} 0 0 1 ${x + w},${end + r}V${base}Z`;
  }
  return `M${x},${base}V${end - r}A${r},${r} 0 0 0 ${x + r},${end}H${x + w - r}A${r},${r} 0 0 0 ${x + w},${end - r}V${base}Z`;
};
