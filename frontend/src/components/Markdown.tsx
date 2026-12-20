import "katex/dist/katex.min.css";

import { Global, useTheme } from "@emotion/react";
import {
  type ComponentProps,
  isValidElement,
  memo,
  type ReactNode,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import ReactMarkdown from "react-markdown";
import rehypeHighlight from "rehype-highlight";
import rehypeKatex from "rehype-katex";
import remarkBreaks from "remark-breaks";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";

import { figureFrame } from "../figure";
import { haloMermaid } from "../mermaid-halo";
import { type ContentPalette, usePalette } from "../palette";
import Chart from "./Chart";
import SourceFallback from "./Figure";

const isExternal = (href: string | undefined) => !!href && /^https?:\/\//i.test(href);

/**
 * Pre-process streaming markdown so a half-arrived fenced code block still
 * renders as code. While a model is mid-stream a ``` may have opened
 * without its closing partner — without rebalancing, rehype-highlight
 * either drops the block or treats the rest of the message as code.
 */
const balanceFences = (s: string) => {
  const matches = s.match(/```/g);
  if (matches && matches.length % 2 === 1) {
    return `${s}\n\`\`\`\n`;
  }
  return s;
};

/**
 * Pull the fenced language hint off the inner `<code>` element that
 * react-markdown renders inside a `<pre>`. The plugin attaches the
 * language via `className="language-foo"`. Returns `null` when the
 * fence had no language hint at all (e.g. plain ``` without a tag).
 */
const extractLanguage = (children: ReactNode): string | null => {
  if (!isValidElement(children)) return null;
  const className = (children.props as { className?: string }).className ?? "";
  const match = /language-([\w+-]+)/.exec(className);
  if (!match) return null;
  // highlight.js maps a handful of common aliases; keep what the
  // fence said, but tidy `language-` off for display.
  return match[1];
};

/// Recursively pull the plain-text source out of a `<pre>`'s children
/// tree. react-markdown nests text inside a `<code>` element whose
/// children are usually a single string but can be split when remark
/// breaks lines.
const extractText = (children: ReactNode): string => {
  if (typeof children === "string") return children;
  if (typeof children === "number") return String(children);
  if (Array.isArray(children)) return children.map(extractText).join("");
  if (isValidElement(children)) {
    return extractText((children.props as { children?: ReactNode }).children ?? null);
  }
  return "";
};

/// Lazy-imported mermaid renderer. Diagrams render only when a
/// ```mermaid fence shows up — the package is ~1 MB and shouldn't
/// land in every chat session. On parse error we fall back to the
/// source as a plain code block so a malformed / mid-stream diagram
/// still shows something readable.
let mermaidPromise: Promise<typeof import("mermaid")["default"]> | null = null;
let mermaidLastDark: boolean | null = null;
const loadMermaid = async (dark: boolean) => {
  if (!mermaidPromise) {
    mermaidPromise = import("mermaid").then((m) => m.default);
  }
  const mermaid = await mermaidPromise;
  if (mermaidLastDark !== dark) {
    mermaid.initialize({
      startOnLoad: false,
      theme: "base",
      themeVariables: haloMermaid(dark),
      securityLevel: "strict",
    });
    mermaidLastDark = dark;
  }
  return mermaid;
};

const MermaidDiagram = ({ source, dark }: { source: string; dark: boolean }) => {
  const theme = useTheme();
  const palette = usePalette();
  const frameRef = useRef<HTMLDivElement>(null);
  const [svg, setSvg] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Lazy state init — Math.random must not run during render.
  const [diagramId] = useState(() => `mmd-${Math.random().toString(36).slice(2, 10)}`);

  useEffect(() => {
    let cancelled = false;
    if (!source.trim()) {
      // Intentional reset so a mid-stream empty fence clears any
      // previously-rendered diagram.
      setSvg(null);
      setError(null);
      return;
    }
    (async () => {
      try {
        const mermaid = await loadMermaid(dark);
        const { svg: rendered } = await mermaid.render(diagramId, source);
        if (cancelled) return;
        setSvg(rendered);
        setError(null);
      } catch (e) {
        if (cancelled) return;
        setError(e instanceof Error ? e.message : String(e));
        setSvg(null);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [source, dark, diagramId]);

  // Mermaid draws every pie label in one colour; each slice's label takes the
  // ink that reads on that slice. Paths and labels come from one list, in order.
  useLayoutEffect(() => {
    const root = frameRef.current;
    if (!svg || !root) return;
    const fills = [...root.querySelectorAll("path.pieCircle")].map(
      (p) => p.getAttribute("fill")?.toLowerCase() ?? "",
    );
    root.querySelectorAll<SVGTextElement>("text.slice").forEach((label, i) => {
      const slot = palette.series.indexOf(fills[i]);
      if (slot >= 0) label.style.fill = palette.seriesInk[slot];
    });
  }, [svg, palette]);

  if (svg) {
    return (
      <div
        ref={frameRef}
        css={{
          ...figureFrame(theme),
          overflowX: "auto",
          "& svg": { maxWidth: "100%", height: "auto" },
        }}
        // biome-ignore lint/security/noDangerouslySetInnerHtml: Mermaid renders our own text with securityLevel "strict", which strips scripts and handlers
        dangerouslySetInnerHTML={{ __html: svg }}
      />
    );
  }
  return <SourceFallback source={source} label="mermaid" error={error} />;
};

const CodeBlock = ({ children, ...rest }: ComponentProps<"pre">) => {
  const theme = useTheme();
  const preRef = useRef<HTMLPreElement>(null);
  const [copied, setCopied] = useState(false);
  const language = extractLanguage(children);

  if (language === "mermaid") {
    return <MermaidDiagram source={extractText(children)} dark={theme.mode === "dark"} />;
  }
  if (language === "chart") {
    return <Chart source={extractText(children)} />;
  }

  const handleCopy = async () => {
    const text = preRef.current?.textContent ?? "";
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      // clipboard write can fail on non-secure contexts; swallow silently
    }
  };

  return (
    <div css={{ position: "relative" }}>
      <pre ref={preRef} {...rest}>
        {children}
      </pre>
      {language && (
        <span
          aria-hidden
          css={{
            position: "absolute",
            top: 6,
            left: 10,
            padding: "1px 6px",
            fontFamily: "ui-monospace, SFMono-Regular, Menlo, Monaco, monospace",
            fontSize: 10,
            letterSpacing: 0.3,
            textTransform: "lowercase",
            color: theme.colors.text.muted,
            background: theme.colors.background.main,
            border: `1px solid ${theme.colors.border}`,
            borderRadius: 4,
            opacity: 0.85,
            pointerEvents: "none",
          }}
        >
          {language}
        </span>
      )}
      <button
        type="button"
        onClick={handleCopy}
        aria-label={copied ? "code copied" : "copy code"}
        css={{
          position: "absolute",
          top: 6,
          right: 6,
          padding: "2px 8px",
          fontFamily: "ui-monospace, SFMono-Regular, Menlo, Monaco, monospace",
          fontSize: 11,
          color: theme.colors.text.muted,
          background: theme.colors.background.main,
          border: `1px solid ${theme.colors.border}`,
          borderRadius: 4,
          cursor: "pointer",
          opacity: 0.75,
          "&:hover, &:focus-visible": {
            opacity: 1,
            color: theme.colors.text.main,
          },
        }}
      >
        {copied ? "copied" : "copy"}
      </button>
    </div>
  );
};

const components: ComponentProps<typeof ReactMarkdown>["components"] = {
  pre: ({ children, ...rest }) => <CodeBlock {...rest}>{children}</CodeBlock>,
  a: ({ href, children, ...rest }) =>
    isExternal(href) ? (
      <a {...rest} href={href} target="_blank" rel="noopener noreferrer">
        {children}
      </a>
    ) : (
      <a {...rest} href={href}>
        {children}
      </a>
    ),
  table: ({ children, ...rest }) => (
    <div
      css={{
        overflowX: "auto",
        margin: "0.5em 0",
        WebkitOverflowScrolling: "touch",
      }}
    >
      <table {...rest}>{children}</table>
    </div>
  ),
  img: ({ alt, ...rest }) => (
    <img
      {...rest}
      alt={alt ?? ""}
      loading="lazy"
      css={{
        maxWidth: "100%",
        height: "auto",
        borderRadius: 4,
        display: "block",
      }}
    />
  ),
};

/**
 * Render assistant content as markdown. Streaming-safe: re-parses on every
 * delta but content is small enough that this is cheap.
 *
 * Code highlighting via rehype-highlight (highlight.js), coloured from the
 * content palette. ```mermaid and ```chart fences render as figures.
 *
 * SECURITY: rehype-raw is intentionally NOT used. Raw HTML in the model's
 * output is escaped, not rendered.
 */
const Markdown = ({ children }: { children: string }) => {
  const theme = useTheme();
  const palette = usePalette();
  const codeBg = theme.mode === "dark" ? "rgba(255,255,255,0.06)" : "rgba(0,0,0,0.05)";

  return (
    <>
      <Global styles={highlightCss(theme.colors.text.main, palette)} />
      <div
        css={{
          ...theme.typography.body1,
          color: theme.colors.text.main,
          lineHeight: 1.55,
          "p, ul, ol, pre, blockquote, table": { margin: "0.5em 0" },
          "p:first-of-type": { marginTop: 0 },
          "p:last-of-type": { marginBottom: 0 },
          "ul, ol": { paddingLeft: "1.4em" },
          "li + li": { marginTop: 4 },
          a: {
            color: theme.colors.text.main,
            textDecoration: "underline",
            textDecorationColor: theme.colors.activity.on,
            textUnderlineOffset: 2,
          },
          "h1, h2, h3, h4": {
            fontFamily: theme.fonts.heading,
            fontWeight: 500,
            margin: "1em 0 0.4em",
            lineHeight: 1.25,
          },
          h1: { fontSize: 22 },
          h2: { fontSize: 19 },
          h3: { fontSize: 17 },
          h4: { fontSize: 15 },
          "code:not(pre code)": {
            background: codeBg,
            padding: "1px 5px",
            borderRadius: 4,
            fontSize: "0.9em",
            fontFamily: "ui-monospace, SFMono-Regular, Menlo, Monaco, monospace",
          },
          pre: {
            background: theme.colors.background.light,
            border: `1px solid ${theme.colors.border}`,
            borderRadius: theme.border.radius,
            // The top band holds the language badge and the copy button.
            padding: "32px 12px 10px",
            overflowX: "auto",
            fontSize: "0.88em",
            lineHeight: 1.5,
          },
          "pre code": {
            background: "transparent",
            padding: 0,
            fontFamily: "ui-monospace, SFMono-Regular, Menlo, Monaco, monospace",
          },
          blockquote: {
            borderLeft: `3px solid ${theme.colors.border}`,
            paddingLeft: 12,
            color: theme.colors.text.muted,
            margin: "0.5em 0",
          },
          table: {
            borderCollapse: "collapse",
            width: "100%",
            fontSize: "0.92em",
          },
          "th, td": {
            border: `1px solid ${theme.colors.border}`,
            padding: "4px 8px",
            textAlign: "left",
          },
          th: {
            background: theme.colors.background.light,
            fontFamily: theme.fonts.heading,
            fontWeight: 500,
          },
          hr: {
            border: "none",
            borderTop: `1px solid ${theme.colors.border}`,
            margin: "1em 0",
          },
          ".katex-display": {
            margin: "0.6em 0",
            overflowX: "auto",
            overflowY: "hidden",
          },
          ".katex": {
            fontSize: "1.05em",
          },
        }}
      >
        <ReactMarkdown
          remarkPlugins={[remarkGfm, remarkBreaks, remarkMath]}
          rehypePlugins={[
            [rehypeHighlight, { detect: true, ignoreMissing: true }],
            [rehypeKatex, { strict: false, output: "html" }],
          ]}
          components={components}
        >
          {balanceFences(children)}
        </ReactMarkdown>
      </div>
    </>
  );
};

/**
 * highlight.js scopes mapped onto the content palette's syntax inks. Emitted
 * per `theme.mode` so the in-app theme setting beats prefers-color-scheme.
 */
const highlightCss = (text: string, { syntax: s }: ContentPalette) => `
.hljs { color: ${text}; background: transparent; }
.hljs-keyword,.hljs-doctag,.hljs-meta,.hljs-meta .hljs-keyword,.hljs-template-tag,.hljs-variable.language_ { color: ${s.keyword}; }
.hljs-title,.hljs-title.function_,.hljs-section,.hljs-link { color: ${s.title}; }
.hljs-title.class_,.hljs-title.class_.inherited__,.hljs-type,.hljs-built_in { color: ${s.type}; }
.hljs-string,.hljs-regexp,.hljs-meta .hljs-string,.hljs-char.escape_ { color: ${s.string}; }
.hljs-number,.hljs-literal,.hljs-symbol,.hljs-bullet { color: ${s.number}; }
.hljs-attr,.hljs-attribute,.hljs-property,.hljs-variable,.hljs-template-variable,.hljs-selector-attr,.hljs-selector-class,.hljs-selector-id,.hljs-selector-pseudo { color: ${s.attr}; }
.hljs-name,.hljs-tag,.hljs-selector-tag,.hljs-quote { color: ${s.tag}; }
.hljs-comment,.hljs-code,.hljs-formula { color: ${s.comment}; font-style: italic; }
.hljs-section,.hljs-strong { font-weight: 600; }
.hljs-emphasis { font-style: italic; }
.hljs-link { text-decoration: underline; }
.hljs-addition { color: ${s.string}; background: ${s.additionBg}; }
.hljs-deletion { color: ${s.tag}; background: ${s.deletionBg}; }
`;

export default memo(Markdown);
