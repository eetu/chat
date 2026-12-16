# Renderer extensions

`Markdown.tsx` leaves these features out on purpose. Add one when a real conversation
needs it, not before.

## Heading anchors

```sh
yarn add rehype-slug rehype-autolink-headings
```

Add both to `rehypePlugins` after `rehypeKatex`:

```ts
[rehypeSlug],
[rehypeAutolinkHeadings, { behavior: "wrap" }],
```

Anchors help only when a reply links to its own sections (`[Section](#section)`), which
is rare in chat.

## Emoji shortcodes

```sh
yarn add remark-emoji
```

Add it to `remarkPlugins` before `remarkGfm` to turn `:smile:` into an emoji. Models
usually write the emoji itself, so this helps only with one that keeps writing
shortcodes.

## Callouts

```sh
yarn add remark-directive
```

The plugin parses `:::note` and `:::warning` blocks, and the `components` map then needs
a look for each kind. Models write these blocks only when the prompt asks for them.

## Balancing `$$` while streaming

`balanceFences` in `Markdown.tsx` closes an open code fence while a reply streams in. A
half-finished `$$` block looks broken in the same way, and can be fixed in the same way by
appending a `$$` when their number is odd. Don't do this for single `$`, because
prices and regular expressions use it too.
