import { contentPalette } from "./palette";

/**
 * halo-design's Mermaid theme (`assets/mermaid-halo.md`): nodes are cards,
 * subgraphs are bg-light panels, edges are quiet grey. The family asset leaves
 * every categorical diagram grey-plus-accent; chat fills pie slices, git
 * branches, mindmap/timeline sections and xychart lines from its content
 * palette instead, so a diagram's parts can be told apart.
 */
const base = {
  light: {
    background: "#ffffff",
    mainBkg: "#ffffff",
    primaryColor: "#ffffff",
    primaryTextColor: "#525252",
    primaryBorderColor: "#d3d3d3",
    secondaryColor: "#fbfbfb",
    secondaryTextColor: "#525252",
    secondaryBorderColor: "#d3d3d3",
    tertiaryColor: "#fbfbfb",
    tertiaryTextColor: "#525252",
    tertiaryBorderColor: "#d3d3d3",
    textColor: "#525252",
    titleColor: "#525252",
    lineColor: "#767676",
    nodeBorder: "#d3d3d3",
    nodeTextColor: "#525252",
    clusterBkg: "#fbfbfb",
    clusterBorder: "#d3d3d3",
    edgeLabelBackground: "#ffffff",
    noteBkgColor: "#ffedcf",
    noteTextColor: "#1a1a1a",
    noteBorderColor: "#ffedcf",
    errorBkgColor: "#ff6347",
    errorTextColor: "#1a1a1a",
    actorBkg: "#ffffff",
    actorBorder: "#d3d3d3",
    actorTextColor: "#525252",
    actorLineColor: "#767676",
    signalColor: "#525252",
    signalTextColor: "#525252",
    labelBoxBkgColor: "#fbfbfb",
    labelBoxBorderColor: "#d3d3d3",
    labelTextColor: "#525252",
    loopTextColor: "#525252",
    activationBkgColor: "#ffedcf",
    activationBorderColor: "#f78f08",
    pieStrokeColor: "#ffffff",
    pieOuterStrokeColor: "#ffffff",
  },
  dark: {
    darkMode: true,
    background: "#252525",
    mainBkg: "#252525",
    primaryColor: "#252525",
    primaryTextColor: "#ededed",
    primaryBorderColor: "#3a3a3a",
    secondaryColor: "#1c1c1c",
    secondaryTextColor: "#ededed",
    secondaryBorderColor: "#3a3a3a",
    tertiaryColor: "#1c1c1c",
    tertiaryTextColor: "#ededed",
    tertiaryBorderColor: "#3a3a3a",
    textColor: "#ededed",
    titleColor: "#ededed",
    lineColor: "#9c9c9c",
    nodeBorder: "#3a3a3a",
    nodeTextColor: "#ededed",
    clusterBkg: "#1c1c1c",
    clusterBorder: "#3a3a3a",
    edgeLabelBackground: "#252525",
    noteBkgColor: "#4f3a1f",
    noteTextColor: "#ededed",
    noteBorderColor: "#4f3a1f",
    errorBkgColor: "#ff8a8a",
    errorTextColor: "#1a1a1a",
    actorBkg: "#252525",
    actorBorder: "#3a3a3a",
    actorTextColor: "#ededed",
    actorLineColor: "#9c9c9c",
    signalColor: "#ededed",
    signalTextColor: "#ededed",
    labelBoxBkgColor: "#1c1c1c",
    labelBoxBorderColor: "#3a3a3a",
    labelTextColor: "#ededed",
    loopTextColor: "#ededed",
    activationBkgColor: "#4f3a1f",
    activationBorderColor: "#f78f08",
    pieStrokeColor: "#252525",
    pieOuterStrokeColor: "#252525",
  },
};

export const haloMermaid = (dark: boolean) => {
  const { series, seriesInk } = contentPalette(dark ? "dark" : "light");
  const text = dark ? "#ededed" : "#525252";
  const scale: Record<string, string> = {};
  series.forEach((color, i) => {
    scale[`pie${i + 1}`] = color;
    scale[`cScale${i}`] = color;
    scale[`cScaleLabel${i}`] = seriesInk[i];
    scale[`git${i}`] = color;
    scale[`gitBranchLabel${i}`] = seriesInk[i];
  });
  return {
    ...(dark ? base.dark : base.light),
    ...scale,
    fontFamily: "Inter, system-ui, sans-serif",
    fontSize: "14px",
    pieSectionTextColor: dark ? "#1a1a1a" : "#ffffff",
    pieTitleTextColor: text,
    pieLegendTextColor: text,
    pieStrokeWidth: "2px",
    pieOuterStrokeWidth: "0px",
    pieOpacity: "1",
    xyChart: {
      backgroundColor: dark ? "#252525" : "#ffffff",
      titleColor: text,
      xAxisLabelColor: text,
      xAxisTitleColor: text,
      xAxisTickColor: dark ? "#3a3a3a" : "#d3d3d3",
      xAxisLineColor: dark ? "#3a3a3a" : "#d3d3d3",
      yAxisLabelColor: text,
      yAxisTitleColor: text,
      yAxisTickColor: dark ? "#3a3a3a" : "#d3d3d3",
      yAxisLineColor: dark ? "#3a3a3a" : "#d3d3d3",
      plotColorPalette: series.join(","),
    },
  };
};
