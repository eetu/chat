import { useTheme } from "@emotion/react";

import { badgeCss, MONO } from "../figure";

/** A figure that can't render (yet): its source as a code block, labelled.
 *  Mid-stream this is the half-arrived source; on a real error, still readable. */
const SourceFallback = ({
  source,
  label,
  error,
}: {
  source: string;
  label: string;
  error?: string | null;
}) => {
  const theme = useTheme();
  return (
    <div css={{ position: "relative" }}>
      <pre
        css={{
          background: theme.colors.background.light,
          border: `1px solid ${theme.colors.border}`,
          borderRadius: theme.border.radius,
          padding: "32px 12px 10px",
          overflowX: "auto",
          fontSize: "0.88em",
          fontFamily: MONO,
        }}
      >
        {source}
      </pre>
      <span
        title={error ?? undefined}
        css={{ ...badgeCss(theme, !!error), position: "absolute", top: 6, left: 10 }}
      >
        {error ? `${label} error` : label}
      </span>
    </div>
  );
};

export default SourceFallback;
