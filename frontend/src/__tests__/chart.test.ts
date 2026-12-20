import { describe, expect, it } from "vitest";

import { type Axis, axisDomain, niceTicks, parseChart } from "../chart";

const axis = (over: Partial<Axis> = {}): Axis => ({ origin: 0, broken: false, ...over });

describe("parseChart", () => {
  it("returns null while the JSON is still arriving", () => {
    expect(parseChart('{"type": "line", "series": [{"name": "a", "values": [1, 2')).toBeNull();
  });

  it("explains a spec that parsed but isn't a chart", () => {
    expect(parseChart("[1, 2, 3]")).toBe("expected a JSON object");
    expect(parseChart('{"type": "line"}')).toBe("no series");
    expect(parseChart('{"series": [{"values": ["a", "b"]}]}')).toBe("no numeric values");
  });

  it("reads the documented shape", () => {
    const spec = parseChart(
      JSON.stringify({
        type: "line",
        title: "pirates and warming",
        x: { label: "pirates", values: [35000, 45000, 20000] },
        y: { label: "temperature", unit: "°C" },
        series: [{ name: "temperature", values: [14.2, 14.4, 14.6] }],
      }),
    );
    expect(spec).toMatchObject({
      type: "line",
      title: "pirates and warming",
      xLabel: "pirates",
      xs: [35000, 45000, 20000],
      axes: [{ label: "temperature", unit: "°C", origin: 0, broken: false }],
      series: [{ name: "temperature", values: [14.2, 14.4, 14.6], axis: 0 }],
    });
  });

  it("reads two axes, each series on the one it names", () => {
    const spec = parseChart(
      JSON.stringify({
        type: "line",
        x: { values: ["1880", "1900"] },
        y: [
          { label: "pirates", unit: "thousand", min: 0, max: 20 },
          { label: "temp anomaly", unit: "°C", min: -0.3, max: 1.1, origo: -0.3, break: true },
        ],
        series: [
          { name: "pirates", axis: 0, values: [18, 4.5] },
          { name: "temperature", axis: 1, values: [-0.16, -0.08] },
        ],
      }),
    );
    expect(spec).toMatchObject({
      axes: [
        { label: "pirates", min: 0, max: 20, origin: 0, broken: false },
        { label: "temp anomaly", min: -0.3, max: 1.1, origin: -0.3, broken: true },
      ],
      series: [{ axis: 0 }, { axis: 1 }],
    });
  });

  it("keeps a second axis only while a series reads against it", () => {
    const unused = parseChart(
      '{"y": [{"label": "a"}, {"label": "b"}], "series": [{"values": [1, 2]}]}',
    );
    expect(unused).toMatchObject({ axes: [{ label: "a" }] });
    const lone = parseChart(
      '{"y": [{"label": "a"}, {"label": "b"}], "series": [{"axis": 1, "values": [1]}]}',
    );
    expect(lone).toMatchObject({ axes: [{ label: "b" }], series: [{ axis: 0 }] });
    const noAxis = parseChart('{"y": {"label": "a"}, "series": [{"axis": 1, "values": [1]}]}');
    expect(noAxis).toMatchObject({ axes: [{ label: "a" }], series: [{ axis: 0 }] });
  });

  it("accepts labels/data, pads short series and keeps gaps as null", () => {
    const spec = parseChart(
      JSON.stringify({
        type: "column",
        labels: ["q1", "q2", "q3"],
        series: [{ data: [1, null] }, { name: "b", data: [3, "x", 5] }],
      }),
    );
    expect(spec).toMatchObject({
      type: "bar",
      xs: ["q1", "q2", "q3"],
      series: [
        { name: "series 1", values: [1, null, null] },
        { name: "b", values: [3, null, 5] },
      ],
    });
  });
});

describe("niceTicks", () => {
  it("rounds the domain out to clean steps", () => {
    expect(niceTicks(14.2, 16)).toEqual({ lo: 14, hi: 16, ticks: [14, 14.5, 15, 15.5, 16] });
    expect(niceTicks(0, 47_000)).toMatchObject({ lo: 0, hi: 50_000 });
  });

  it("widens a flat series instead of dividing by zero", () => {
    const { lo, hi } = niceTicks(5, 5);
    expect(lo).toBeLessThan(5);
    expect(hi).toBeGreaterThan(5);
  });
});

describe("axisDomain", () => {
  it("keeps the request's ends exactly, with ticks inside them", () => {
    const { lo, hi, ticks } = axisDomain(axis({ min: -0.3, max: 1.1 }), [-0.16, 1.01], false);
    expect([lo, hi]).toEqual([-0.3, 1.1]);
    expect(ticks).toEqual([-0.2, 0, 0.2, 0.4, 0.6, 0.8, 1]);
  });

  it("rounds out from the data where the request gave no end", () => {
    expect(axisDomain(axis({ min: 0 }), [3, 17], false)).toMatchObject({ lo: 0, hi: 18 });
  });

  it("keeps a bar chart's origin in view", () => {
    expect(axisDomain(axis(), [12, 30], true)).toMatchObject({ lo: 0 });
    expect(axisDomain(axis({ origin: 10 }), [12, 30], true)).toMatchObject({ lo: 10 });
  });

  it("ignores an end that lies past all the data", () => {
    expect(axisDomain(axis({ min: 50 }), [3, 17], false)).toMatchObject({ lo: 2, hi: 18 });
  });
});
