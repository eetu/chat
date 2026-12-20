---
name: chat-design
description: Visual identity for chat (full wordmark "royale with chat.") — a sibling in eetu's homebrew web app family. Layers chat's glyph, wordmark, layout, voice and content palette on top of the shared halo-design tokens and halo-interaction rules. Use when building or styling chat's UI, drawing charts or diagrams in it, or generating branded assets/mocks.
user-invocable: true
---

# chat-design

Shared tokens + conventions come from `halo-design`, behaviour from
`halo-interaction`. In this repo the tokens live, mirrored, in
`frontend/src/themes.ts` (copied verbatim from `../halo`); read them via
`useTheme()` and style with Emotion's `css` prop — never hardcode hex. Below is
chat's delta.

## The four deltas

**Glyph** — a **rounded chat bubble + warm centre dot**. 64×64, `currentColor`
outline with a small tail bottom-left so it reads as a bubble at favicon size,
the one hardcoded color a warm `#f78f08` dot. Stroke ~3, round joins — same
weight as halo's ring. Source: `frontend/public/favicon.svg` (rasters
`icon-{192,512}.png` / `apple-touch-icon.png`; regen recipe in
`frontend/public/README.md`).

**Wordmark** — `royale with` + `chat` + accent period (Pulp Fiction riff on
"Royale with Cheese"). The `.halo-wordmark` markup in Emotion: inline flow, glyph
1.2em on the baseline, the riff weight 400 in `text.muted` ending in `&nbsp;`,
the name Inter 600, `-0.04em`. Collapses to bare `chat.` under 600px. Alternate
short form `le chat.` — use sparingly. Source: `frontend/src/components/Wordmark.tsx`.

**Layout / density** — **two columns, no chrome**: sidebar (wordmark → new chat →
search → conversation list → user row into settings) + thread (centered,
max-width 760px; user input is a right-aligned tinted bubble, assistant output
is a full-width markdown document, no bubble). Composer is one rounded shell
pinned to the bottom. Sparse vs halo's data-density. Single 600px breakpoint
(`src/mq.ts`); below it the sidebar is an off-canvas drawer.

**Voice** — lowercase, terse, mildly pulpy. Numbers and conversations do the
talking. No marketing tone, no exclamation marks, no emoji; Lucide for any in-UI
glyph that isn't the brand mark. Empty/error states get one quotable line each:
- empty landing: *"the path of the righteous prompt is beset on all sides."*
- login gate: *"you brought a knife to a gunfight. sign in first."*
- 404: *"english, motherfucker, do you speak it?"*

## The content palette (a sanctioned deviation)

halo's chrome is greys plus one accent, and chat's chrome stays that way. But a
chat's *replies* carry content that has to tell parts apart — chart series,
diagram slices and branches, highlighted code — and grey-plus-orange can't. So
content gets its own palette, `frontend/src/palette.ts`, and nothing in the
chrome uses it.

- **Source.** Sanzo Wada hues (the `design:color-combinations` skill), stepped in
  OKLCH lightness per mode with hue held. Slots 1–3 are Wada plate 267: Benzol
  Green, Yellow Orange (the accent's neighbour), Blue; then Cossack Green, Blue
  Violet, Carmine Red, Yellow Ocher, Rosolanc Purple.
- **Validated**, not eyeballed, with the `dataviz` skill's `validate_palette.js`
  on bg-main (#fff / #252525): adjacent CVD ΔE ≥ 12.2, normal-vision ΔE ≥ 19.1,
  every slot ≥ 3:1; slots 1–3 pass all-pairs. Syntax inks ≥ 5:1 light, ≥ 7:1 dark
  on the code fence. Re-run the validator when a value moves.
- **Rules.** Assign series in slot order, never cycle; a ninth series goes to the
  table. Text never wears a series colour — labels and values use text tokens,
  and a coloured key sits beside them. Figures (charts, Mermaid) sit on bg-main.
- **The accent keeps its meaning.** `#f78f08` still means "alive" in the chrome.
  Series slot 2 is a darker step of the same hue, and syntax highlighting leaves
  orange out entirely, so code never looks lit.

Charts are a ```chart JSON fence rendered by `Chart.tsx` to the dataviz specs
(2px lines, ≤ 24px bars with a rounded data-end, legend only for 2+ series,
crosshair tooltip listing every series, table view).

**Two y-axes are a deliberate deviation from dataviz**, which forbids them
because whoever picks the scales decides where the lines cross. Chat draws a
second, right-hand axis when the request asks for one, and keeps its `min`,
`max`, `origin` and `break` exactly as given: the requester owns that choice.
Each axis title carries its series' swatches, so which line reads against
which scale is never colour-guessing.

Mermaid uses halo's
`mermaid-halo` theme with categorical parts filled from the palette
(`mermaid-halo.ts`). The backend tells the model about both
(`backend/src/rendering.rs`).

## Interaction deviations from halo-interaction

- **No header, status bar or tool rail.** Chat has no tools and no document
  verbs; the thread is the surface and the sidebar is Navigate. Settings live
  behind the user row at the sidebar's foot, not a gear in a header.
- **The browser's context menu stays on the thread.** Messages are a reading
  surface where copy, look-up and open-link are the verbs people want, so the
  thread is marked `data-browser-menu`. Conversation rows get the app menu
  (right-click or ⋯: open in new tab, rename, delete); elsewhere the browser
  menu is suppressed.
- **A drawer below 600px**, not `halo-panes`' one-pane-at-a-time at 800px — the
  thread is usable at tablet widths beside the sidebar.

## Differences from halo / ocular / scribe

| | chat |
|---|---|
| Stack | Rust (actix-web) SSE proxy → OpenAI-compatible LLM + React 19 SPA (Emotion, TanStack Router) |
| Glyph | chat bubble + warm centre dot |
| Hero element | the streaming assistant message — token-by-token is the only motion |
| Accent use | send button, active-conversation border, user-bubble tint, typing dots, link underlines |
| Extra colour | content palette for charts, diagrams and code (above) |
| Fonts | bundled (`@fontsource`), no Google request — the app shows private data |

## Source-of-truth files

- `frontend/src/themes.ts` — canonical tokens (verbatim mirror of halo).
- `frontend/src/palette.ts` — content palette; `mermaid-halo.ts` — diagram theme.
- `frontend/src/components/Wordmark.tsx` — brand.
- `frontend/src/components/{Sidebar,Composer,MessageView,Markdown,Chart}.tsx` — the screen.
- `frontend/src/components/{Modal,MenuHost,ConfirmHost}.tsx` — dialogs and menus.
- `frontend/public/favicon.svg` — the glyph.
- `frontend/docs/renderer-extensions.md` — markdown features left out on purpose.
