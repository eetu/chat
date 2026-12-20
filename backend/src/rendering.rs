//! What the client draws, told to the model. Every text turn's system message
//! opens with this, so a request like "plot X against Y" comes back as a
//! figure instead of a description or a block of matplotlib.
//!
//! The ```chart shape is the contract with `frontend/src/chart.ts`; change
//! both together.

pub const HINTS: &str = r#"Your reply is rendered as GitHub-flavoured Markdown. Besides text, code and tables, the chat draws three kinds of figure:

- Math: $inline$ and $$display$$ LaTeX.
- Diagrams: a ```mermaid block (flowchart, sequenceDiagram, classDiagram, stateDiagram-v2, erDiagram, gantt, pie, mindmap, timeline, gitGraph).
- Charts: a ```chart block holding one JSON object, for a line, area or bar chart:

```chart
{"type": "line", "title": "rainfall by month", "x": {"label": "month", "values": ["jan", "feb", "mar"]}, "y": {"label": "rainfall", "unit": "mm"}, "series": [{"name": "helsinki", "values": [52, 36, 38]}, {"name": "oslo", "values": [49, 36, 47]}]}
```

"type" is "line", "area" or "bar". Each series has one number per x value, null for a gap; eight series at most. Keep "unit" out of the values.

An axis may set "min" and "max" (its exact ends), "origin" (where bars and areas start, default 0) and "break": true (marks a scale that doesn't reach its origin). Two measures in different units can share the x axis: make "y" a list of two axes, the second drawn on the right, and give each series on it "axis": 1. Where two scales put the lines relative to each other is your choice, so pick "min" and "max" deliberately.

When asked to draw, plot, graph or chart something, answer with one of these blocks rather than describing the picture or writing plotting code. If the user wants made-up or illustrative data, invent plausible numbers. Otherwise use figures only where a picture says more than text."#;

#[cfg(test)]
mod tests {
    use super::HINTS;

    /// The example the model copies must be a chart the client can draw.
    #[test]
    fn chart_example_is_valid() {
        let body = HINTS
            .split("```chart\n")
            .nth(1)
            .and_then(|rest| rest.split("\n```").next())
            .expect("a ```chart example");
        let spec: serde_json::Value = serde_json::from_str(body).expect("valid JSON");
        let xs = spec["x"]["values"].as_array().expect("x.values");
        let series = spec["series"].as_array().expect("series");
        assert_eq!(spec["type"], "line");
        assert!(series.len() >= 2, "the example shows more than one series");
        for s in series {
            assert_eq!(s["values"].as_array().expect("values").len(), xs.len());
        }
    }
}
