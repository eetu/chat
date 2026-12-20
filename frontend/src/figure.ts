import type { Theme } from "@emotion/react";

export const MONO = "ui-monospace, SFMono-Regular, Menlo, Monaco, monospace";

/** The frame every rendered figure (chart, diagram) sits in. bg-main is the
 *  surface the content palette is validated against. */
export const figureFrame = (theme: Theme) => ({
  margin: "0.5em 0",
  padding: "10px 12px",
  background: theme.colors.background.main,
  border: `1px solid ${theme.colors.border}`,
  borderRadius: theme.border.radius,
});

export const badgeCss = (theme: Theme, error = false) => ({
  padding: "1px 6px",
  fontFamily: MONO,
  fontSize: 10,
  color: error ? theme.colors.error : theme.colors.text.muted,
  background: theme.colors.background.main,
  border: `1px solid ${error ? theme.colors.error : theme.colors.border}`,
  borderRadius: 4,
});
