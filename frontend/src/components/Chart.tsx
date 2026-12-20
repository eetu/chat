import { useTheme } from "@emotion/react";
import { type KeyboardEvent, memo, type PointerEvent, useEffect, useRef, useState } from "react";
import {
  type Axis,
  axisDomain,
  barPath,
  type ChartSpec,
  formatter,
  parseChart,
  type Series,
  withUnit,
  xText,
} from "../chart";
import { badgeCss, figureFrame } from "../figure";
import { usePalette } from "../palette";
import SourceFallback from "./Figure";

/** Renders a ```chart fence; the spec and its parser live in `chart.ts`. */

const MAX_SERIES = 8;
const HEIGHT = 240;
const TICK_FONT = 11;
const CHAR_W = 6.4;

const useWidth = () => {
  const ref = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const ro = new ResizeObserver(([entry]) => setWidth(Math.floor(entry.contentRect.width)));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return [ref, width] as const;
};

/** A series' colour beside its name: a stroke for lines, a chip for fills. */
const Swatch = ({ color, line }: { color: string; line: boolean }) => (
  <span
    css={{
      flex: "none",
      background: color,
      ...(line
        ? { width: 14, height: 2, borderRadius: 1 }
        : { width: 10, height: 10, borderRadius: 2 }),
    }}
  />
);

const axisTitle = (axis: Axis) =>
  axis.label && axis.unit ? `${axis.label} (${axis.unit})` : (axis.label ?? axis.unit);

const Plot = ({ spec, width }: { spec: ChartSpec; width: number }) => {
  const theme = useTheme();
  const { series: colors } = usePalette();
  const [hover, setHover] = useState<number | null>(null);
  const shown = spec.series.slice(0, MAX_SERIES);
  const n = spec.xs.length;
  const isBar = spec.type === "bar";
  const single = shown.length === 1;
  const dual = spec.axes.length > 1;
  const muted = theme.colors.text.muted;
  const grid = theme.colors.border;
  const surface = theme.colors.background.main;

  const scales = spec.axes.map((axis, a) => {
    const values = shown
      .filter((s) => s.axis === a)
      .flatMap((s) => s.values)
      .filter((v): v is number => v !== null);
    const { lo, hi, ticks } = axisDomain(axis, values, isBar);
    const format = formatter(Math.max(Math.abs(lo), Math.abs(hi)) >= 10_000);
    const labelW = Math.max(0, ...ticks.map((t) => format.format(t).length)) * CHAR_W;
    return { axis, lo, hi, ticks, format, labelW };
  });
  const main = scales[0];

  // Numbers on x keep their spacing only when they increase; anything else is
  // an ordered category.
  const numericX =
    !isBar &&
    spec.xs.every((v) => typeof v === "number") &&
    spec.xs.every((v, i) => i === 0 || (v as number) > (spec.xs[i - 1] as number));

  // A single line is named by the title; its last value rides the line's end.
  const lastIndex =
    single && !isBar ? shown[0].values.reduce<number>((at, v, i) => (v === null ? at : i), -1) : -1;
  const last = lastIndex >= 0 ? (shown[0].values[lastIndex] as number) : null;
  const endLabel = last === null ? null : withUnit(last, main.axis.unit);
  const left = main.labelW + 10;
  const right = dual ? scales[1].labelW + 12 : endLabel ? endLabel.length * CHAR_W + 14 : 12;
  const top = 10;
  const bottom = spec.xLabel ? 42 : 24;
  const plotW = Math.max(40, width - left - right);
  const plotH = HEIGHT - top - bottom;
  const floor = top + plotH;

  const ys = scales.map(
    ({ lo, hi }) =>
      (v: number) =>
        floor - ((v - lo) / (hi - lo || 1)) * plotH,
  );
  // Where bars and areas grow from: the axis' origin, or the nearer end when
  // the request's scale leaves it out.
  const bases = scales.map(({ axis, lo, hi }, a) => ys[a](Math.min(Math.max(axis.origin, lo), hi)));
  const band = plotW / Math.max(1, n);
  // Vertical axis lines show for a second axis or a break; lines and points
  // then keep clear of them.
  const ruled = dual || scales.some((s) => s.axis.broken);
  const inset = ruled && !isBar ? 10 : 0;
  const span = plotW - 2 * inset;
  const xFirst = spec.xs[0] as number;
  const xSpan = (spec.xs[n - 1] as number) - xFirst || 1;
  const x = (i: number) =>
    isBar
      ? left + band * (i + 0.5)
      : numericX
        ? left + inset + (((spec.xs[i] as number) - xFirst) / xSpan) * span
        : left + inset + (n === 1 ? span / 2 : (i / (n - 1)) * span);

  // Thin the x labels until they stop colliding.
  const maxLabel = Math.max(...spec.xs.map((v) => xText(v).length)) * CHAR_W + 12;
  const slot = isBar ? band : span / Math.max(1, n - 1);
  const every = Math.max(1, Math.ceil(maxLabel / Math.max(1, slot)));

  const nearest = (px: number) => {
    if (isBar) return Math.min(n - 1, Math.max(0, Math.floor((px - left) / band)));
    let best = 0;
    for (let i = 1; i < n; i++) if (Math.abs(x(i) - px) < Math.abs(x(best) - px)) best = i;
    return best;
  };
  const onMove = (e: PointerEvent<SVGRectElement>) => {
    const box = e.currentTarget.ownerSVGElement?.getBoundingClientRect();
    if (box) setHover(nearest(e.clientX - box.left));
  };
  const onKey = (e: KeyboardEvent<SVGSVGElement>) => {
    if (e.key === "ArrowRight") setHover((h) => Math.min(n - 1, (h ?? -1) + 1));
    else if (e.key === "ArrowLeft") setHover((h) => Math.max(0, (h ?? n) - 1));
    else if (e.key === "Escape") setHover(null);
    else return;
    e.preventDefault();
  };

  const groupW = Math.min(band * 0.72, shown.length * 24 + (shown.length - 1) * 2);
  const barW = Math.min(24, (groupW - (shown.length - 1) * 2) / shown.length);
  const markers = !isBar && n <= 24;

  // Unbroken runs of points; a null value breaks the line rather than dropping to zero.
  const runs = (s: Series) => {
    const y = ys[s.axis];
    const out: [number, number][][] = [];
    let run: [number, number][] = [];
    s.values.forEach((v, i) => {
      if (v === null) {
        if (run.length) out.push(run);
        run = [];
      } else run.push([x(i), y(v)]);
    });
    if (run.length) out.push(run);
    return out;
  };
  const linePath = (run: [number, number][]) =>
    run.map(([px, py], i) => `${i ? "L" : "M"}${px},${py}`).join("");
  const areaPath = (run: [number, number][], base: number) =>
    `${linePath(run)}V${base}H${run[0][0]}Z`;

  // The axis-break mark: two slashes across the axis just above the floor,
  // the gap between them cut out of the axis line.
  const breakMark = (cx: number) => {
    const cy = floor - 10;
    return (
      <g key={`break-${cx}`}>
        <polygon
          points={`${cx - 5},${cy + 2} ${cx + 5},${cy - 2} ${cx + 5},${cy + 2} ${cx - 5},${cy + 6}`}
          fill={surface}
        />
        <line x1={cx - 5} y1={cy + 2} x2={cx + 5} y2={cy - 2} stroke={muted} strokeWidth={1.25} />
        <line x1={cx - 5} y1={cy + 6} x2={cx + 5} y2={cy + 2} stroke={muted} strokeWidth={1.25} />
      </g>
    );
  };
  const edges = [left, left + plotW];

  const tipLeft = hover === null ? 0 : x(hover);
  const tipOnLeft = tipLeft > width * 0.6;
  const titled = scales.some((s) => axisTitle(s.axis));

  return (
    <>
      {(titled || dual) && (
        <div
          css={{
            display: "flex",
            justifyContent: "space-between",
            gap: 12,
            marginBottom: 2,
            fontSize: TICK_FONT,
            lineHeight: "14px",
            color: muted,
          }}
        >
          {scales.map((s, a) => (
            <span
              key={a === 0 ? "left" : "right"}
              css={{ display: "inline-flex", alignItems: "center", gap: 6 }}
            >
              {dual &&
                shown.map((ser, si) =>
                  ser.axis === a ? (
                    <Swatch
                      key={ser.name + String(si)}
                      color={colors[si]}
                      line={spec.type === "line"}
                    />
                  ) : null,
                )}
              {axisTitle(s.axis)}
            </span>
          ))}
        </div>
      )}
      <div css={{ position: "relative" }}>
        <svg
          width={width}
          height={HEIGHT}
          role="img"
          aria-label={`${spec.title ?? `${spec.type} chart`}: ${shown.map((s) => s.name).join(", ")}`}
          // biome-ignore lint/a11y/noNoninteractiveTabindex: arrow keys step the crosshair, so the chart takes focus
          tabIndex={0}
          onKeyDown={onKey}
          onBlur={() => setHover(null)}
          css={{
            display: "block",
            overflow: "visible",
            fontFamily: theme.fonts.body,
            fontVariantNumeric: "tabular-nums",
            outline: "none",
            "&:focus-visible": {
              outline: `2px solid ${theme.colors.activity.on}`,
              outlineOffset: 2,
            },
          }}
        >
          {main.ticks.map((t) => (
            <g key={t}>
              <line x1={left} x2={left + plotW} y1={ys[0](t)} y2={ys[0](t)} stroke={grid} />
              <text
                x={left - 8}
                y={ys[0](t)}
                dy="0.32em"
                textAnchor="end"
                fontSize={TICK_FONT}
                fill={muted}
              >
                {main.format.format(t)}
              </text>
            </g>
          ))}
          <line x1={left} x2={left + plotW} y1={floor} y2={floor} stroke={grid} />
          {dual && (
            <g>
              <line x1={left + plotW} x2={left + plotW} y1={top} y2={floor} stroke={grid} />
              {scales[1].ticks.map((t) => (
                <g key={t}>
                  <line
                    x1={left + plotW}
                    x2={left + plotW + 4}
                    y1={ys[1](t)}
                    y2={ys[1](t)}
                    stroke={grid}
                  />
                  <text
                    x={left + plotW + 8}
                    y={ys[1](t)}
                    dy="0.32em"
                    fontSize={TICK_FONT}
                    fill={muted}
                  >
                    {scales[1].format.format(t)}
                  </text>
                </g>
              ))}
            </g>
          )}
          {scales.map((s, a) =>
            s.axis.broken ? (
              <g key={a === 0 ? "left" : "right"}>
                {a === 0 && <line x1={left} x2={left} y1={top} y2={floor} stroke={grid} />}
                {breakMark(edges[a])}
              </g>
            ) : null,
          )}
          {spec.xs.map((v, i) =>
            i % every === 0 ? (
              <text
                // biome-ignore lint/suspicious/noArrayIndexKey: x values may repeat; position is the identity
                key={i}
                x={x(i)}
                y={floor + 16}
                textAnchor="middle"
                fontSize={TICK_FONT}
                fill={muted}
              >
                {xText(v)}
              </text>
            ) : null,
          )}
          {spec.xLabel && (
            <text
              x={left + plotW / 2}
              y={HEIGHT - 4}
              textAnchor="middle"
              fontSize={TICK_FONT}
              fill={muted}
            >
              {spec.xLabel}
            </text>
          )}

          {isBar && hover !== null && (
            <rect
              x={left + band * hover}
              y={top}
              width={band}
              height={plotH}
              fill={theme.colors.text.main}
              opacity={0.05}
            />
          )}
          {isBar &&
            shown.map((s, si) =>
              s.values.map((v, i) =>
                v === null ? null : (
                  <path
                    // biome-ignore lint/suspicious/noArrayIndexKey: one bar per (series, x) slot
                    key={`${si}-${i}`}
                    d={barPath(
                      x(i) - groupW / 2 + si * (barW + 2),
                      barW,
                      bases[s.axis],
                      ys[s.axis](v),
                    )}
                    fill={colors[si]}
                  />
                ),
              ),
            )}
          {isBar &&
            single &&
            n <= 12 &&
            shown[0].values.map((v, i) =>
              v === null ? null : (
                <text
                  // biome-ignore lint/suspicious/noArrayIndexKey: one label per x slot
                  key={i}
                  x={x(i)}
                  y={v >= main.axis.origin ? ys[0](v) - 5 : ys[0](v) + 13}
                  textAnchor="middle"
                  fontSize={TICK_FONT}
                  fill={theme.colors.text.main}
                >
                  {main.format.format(v)}
                </text>
              ),
            )}

          {!isBar && hover !== null && (
            <line x1={x(hover)} x2={x(hover)} y1={top} y2={floor} stroke={muted} />
          )}
          {!isBar &&
            shown.map((s, si) => (
              <g key={s.name + String(si)}>
                {spec.type === "area" &&
                  runs(s).map((run) => (
                    <path
                      key={`a${run[0][0]}`}
                      d={areaPath(run, bases[s.axis])}
                      fill={colors[si]}
                      opacity={0.1}
                    />
                  ))}
                {runs(s).map((run) => (
                  <path
                    key={run[0][0]}
                    d={linePath(run)}
                    fill="none"
                    stroke={colors[si]}
                    strokeWidth={2}
                    strokeLinejoin="round"
                    strokeLinecap="round"
                  />
                ))}
                {s.values.map((v, i) =>
                  v !== null && (markers || i === hover) ? (
                    <circle
                      // biome-ignore lint/suspicious/noArrayIndexKey: one marker per x slot
                      key={i}
                      cx={x(i)}
                      cy={ys[s.axis](v)}
                      r={4}
                      fill={colors[si]}
                      stroke={surface}
                      strokeWidth={2}
                    />
                  ) : null,
                )}
              </g>
            ))}
          {endLabel && last !== null && (
            <text
              x={x(lastIndex) + 8}
              y={ys[0](last)}
              dy="0.32em"
              fontSize={TICK_FONT}
              fill={theme.colors.text.main}
            >
              {endLabel}
            </text>
          )}

          <rect
            x={left}
            y={top}
            width={plotW}
            height={plotH}
            fill="transparent"
            onPointerMove={onMove}
            onPointerDown={onMove}
            onPointerLeave={() => setHover(null)}
          />
        </svg>

        {hover !== null && (
          <div
            role="status"
            css={{
              position: "absolute",
              top: top,
              ...(tipOnLeft ? { right: width - tipLeft + 12 } : { left: tipLeft + 12 }),
              pointerEvents: "none",
              background: theme.colors.background.main,
              border: `1px solid ${theme.colors.border}`,
              borderRadius: theme.border.radius,
              boxShadow: theme.shadows.main,
              padding: "6px 10px",
              fontSize: 12,
              fontVariantNumeric: "tabular-nums",
              whiteSpace: "nowrap",
              zIndex: 2,
            }}
          >
            <div css={{ color: muted, marginBottom: 2 }}>{xText(spec.xs[hover])}</div>
            {shown.map((s, si) => (
              <div
                key={s.name + String(si)}
                css={{ display: "flex", alignItems: "center", gap: 6 }}
              >
                <Swatch color={colors[si]} line />
                <strong css={{ color: theme.colors.text.main, fontWeight: 600 }}>
                  {s.values[hover] === null
                    ? "–"
                    : withUnit(s.values[hover] as number, spec.axes[s.axis].unit)}
                </strong>
                <span css={{ color: muted }}>{s.name}</span>
              </div>
            ))}
          </div>
        )}
      </div>
    </>
  );
};

/** The values without the picture. Sits inside the markdown body, so it takes
 *  the body's table styles; numbers align right. */
const DataTable = ({ spec }: { spec: ChartSpec }) => {
  const theme = useTheme();
  const right = { textAlign: "right" as const };
  return (
    <div css={{ overflowX: "auto", fontVariantNumeric: "tabular-nums" }}>
      <table css={{ margin: 0 }}>
        <thead>
          <tr>
            <th>{spec.xLabel ?? ""}</th>
            {spec.series.map((s, si) => (
              <th key={s.name + String(si)} style={right}>
                {s.name}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {spec.xs.map((v, i) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: x values may repeat; the row index is the identity
            <tr key={i}>
              <td css={{ color: theme.colors.text.muted }}>{xText(v)}</td>
              {spec.series.map((s, si) => (
                <td key={s.name + String(si)} style={right}>
                  {s.values[i] === null
                    ? "–"
                    : withUnit(s.values[i] as number, spec.axes[s.axis].unit)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
};

const Legend = ({ spec }: { spec: ChartSpec }) => {
  const theme = useTheme();
  const { series: colors } = usePalette();
  return (
    <div css={{ display: "flex", flexWrap: "wrap", gap: "4px 14px", margin: "2px 0 8px" }}>
      {spec.series.slice(0, MAX_SERIES).map((s, si) => (
        <span
          key={s.name + String(si)}
          css={{ display: "inline-flex", alignItems: "center", gap: 6, fontSize: 12 }}
        >
          <Swatch color={colors[si]} line={spec.type === "line"} />
          <span css={{ color: theme.colors.text.main }}>{s.name}</span>
        </span>
      ))}
    </div>
  );
};

const Chart = ({ source }: { source: string }) => {
  const theme = useTheme();
  const [ref, width] = useWidth();
  const [table, setTable] = useState(false);
  const parsed = parseChart(source);

  if (parsed === null || typeof parsed === "string") {
    return <SourceFallback source={source} label="chart" error={parsed} />;
  }
  const hidden = parsed.series.length - MAX_SERIES;
  // With one series per axis, the swatched axis titles are the key.
  const legend =
    parsed.series.length > 1 && !(parsed.axes.length > 1 && parsed.series.length === 2);

  return (
    <figure css={{ ...figureFrame(theme), position: "relative" }}>
      <div css={{ display: "flex", alignItems: "baseline", gap: 8, marginBottom: 4 }}>
        {parsed.title && (
          <figcaption css={{ fontSize: 14, fontWeight: 600, color: theme.colors.text.main }}>
            {parsed.title}
          </figcaption>
        )}
        <button
          type="button"
          onClick={() => setTable((t) => !t)}
          aria-pressed={table}
          css={{
            ...badgeCss(theme),
            marginLeft: "auto",
            fontSize: 11,
            cursor: "pointer",
            "&:hover, &:focus-visible": { color: theme.colors.text.main },
          }}
        >
          {table ? "chart" : "table"}
        </button>
      </div>
      {legend && !table && <Legend spec={parsed} />}
      <div ref={ref}>
        {table ? <DataTable spec={parsed} /> : width > 0 && <Plot spec={parsed} width={width} />}
      </div>
      {hidden > 0 && !table && (
        <div css={{ fontSize: 12, color: theme.colors.text.muted, marginTop: 4 }}>
          {`${hidden} more series in the table`}
        </div>
      )}
    </figure>
  );
};

export default memo(Chart);
