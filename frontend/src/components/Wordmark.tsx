import { useTheme } from "@emotion/react";
import { Link } from "@tanstack/react-router";
import { memo } from "react";

import { mq } from "../mq";

type WordmarkProps = {
  size?: number;
  short?: boolean;
};

/**
 * Brand mark: "royale with chat." — a Pulp Fiction riff. halo-design's
 * `.halo-wordmark` markup in Emotion: plain inline flow (a flex gap would land
 * between the name and its dot), the glyph sized in em and set on the text
 * baseline, the riff lighter and muted, collapsing to `chat.` under 600px.
 */
const Wordmark = ({ size = 22, short = false }: WordmarkProps) => {
  const theme = useTheme();
  const accent = theme.colors.activity.on;

  return (
    <Link
      to="/"
      css={{
        fontFamily: theme.fonts.body,
        fontSize: size,
        fontWeight: 600,
        letterSpacing: "-0.04em",
        lineHeight: 1,
        color: theme.colors.text.main,
        textDecoration: "none",
        textTransform: "lowercase",
        whiteSpace: "nowrap",
      }}
    >
      <svg
        viewBox="0 0 64 64"
        fill="none"
        aria-hidden="true"
        css={{ width: "1.2em", height: "1.2em", verticalAlign: "-0.28em", marginRight: "0.4em" }}
      >
        <path
          d="M20 11H44a10 10 0 0 1 10 10V33a10 10 0 0 1-10 10H30l-10 10v-10a10 10 0 0 1-10-10V21a10 10 0 0 1 10-10z"
          stroke="currentColor"
          strokeWidth="3"
          strokeLinejoin="round"
        />
        <circle cx="32" cy="27" r="6" fill={accent} />
      </svg>
      {short ? null : (
        <span
          css={{ fontWeight: 400, color: theme.colors.text.muted, [mq[0]]: { display: "none" } }}
        >
          royale with&nbsp;
        </span>
      )}
      chat<span css={{ color: accent }}>.</span>
    </Link>
  );
};

export default memo(Wordmark);
