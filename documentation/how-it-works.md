# How it works

chat has a Rust backend and a React frontend. The backend serves the page, keeps
conversations in SQLite, and passes messages on to Ollama and to the services you add.
The browser talks only to the backend; fonts and icons ship with the page.

## Your data

Every conversation, image and document belongs to the user who made it, and there is no
administrator who can read other people's from within the app. Sessions live in an
encrypted cookie that holds only the user's id and name. Users can delete their account,
with everything in it, from the settings page.

## Charts and diagrams

Every text message reaches the model with a short system note saying what the page can
draw ([`rendering.rs`](../backend/src/rendering.rs)): LaTeX maths, Mermaid diagrams, and
charts. So asking for a graph gets you a picture rather than a description of one, or a
block of plotting code.

A chart is a ```` ```chart ```` block holding one JSON object. It can be a line, area or
bar chart with up to eight series:

```json
{"type": "line", "title": "rainfall by month",
 "x": {"label": "month", "values": ["jan", "feb", "mar"]},
 "y": {"label": "rainfall", "unit": "mm"},
 "series": [{"name": "helsinki", "values": [52, 36, 38]}]}
```

The y axis can set `min` and `max`, which the chart keeps exactly. It can also set
`origin`, the value bars and areas grow from (0 unless given), and `"break": true`, which
draws the axis-break mark for a scale that stops short of its origin. Two measures in
different units can share the x axis. Make `y` a list of two axes and put `"axis": 1` on
each series that reads against the second, which is drawn on the right. Each axis title
carries its series' colours. Where two scales place the lines against each other is up to
whoever sets them, so the chart draws them exactly as given.

Hovering, or using the arrow keys once the chart has focus, shows every series at that
point. The table button shows the numbers instead. While a reply streams, the block shows
as source until its JSON is complete. A block that isn't a valid chart stays as source,
marked as an error.

Charts, diagrams and highlighted code share one set of colours. Each is a colour from
Sanzo Wada's 1933 *Dictionary of Color Combinations*, adjusted to stay distinguishable
for colour-blind readers and readable in both themes.

## Dictation

The microphone button records one utterance at a time. The browser listens for speech,
which counts once it has lasted a quarter of a second, and cuts the recording after
0.7 seconds of silence. It sends each piece to whisper.cpp as 16 kHz mono WAV, and the
text arrives in the order you spoke.

Transcribing pieces rather than one long recording means that text already on the screen
never changes. Pieces without speech are thrown away, so the click that stops the
recording doesn't turn into a word.

The language follows the browser's, if that is English, Finnish or Swedish. Otherwise
whisper.cpp guesses. You can fix the language in the settings page.

## Reading aloud

The backend asks Piper for Opus audio and streams it, so playback starts before the whole
reply has been spoken. A browser that can't stream Opus downloads it all first. The voice
follows the language of the conversation, unless you pick one in the settings page.

## Documents

Upload text, Markdown or PDF files in the settings page. A scanned PDF without a text
layer is refused, because there is no text recognition.

1. The backend extracts the text and splits it into overlapping pieces of about 800
   characters.
2. Ollama turns each piece into a vector, using the embedding model you picked. That
   model is stored with the document, so choosing another for new uploads doesn't affect
   old ones.
3. When you send a message, the backend compares it with every piece and gives the model
   the closest few (`RAG_TOP_K`), provided they are similar enough (cosine above 0.3).
4. The documents used are listed under the reply.

If this fails, the model answers without the documents. The comparison goes through all
pieces in memory, which is quick for a few hundred of them.

## Web search

Search runs inside the backend with [daedra](https://crates.io/crates/daedra), which asks
[several public search engines](configuration.md#web-search) at once and needs no API key.
The search button stays on until you turn it off.

The backend searches before the model answers, so the model never decides to search. That
is why it works with models that don't support tools.

- If the message contains a link, the backend reads that page.
- Otherwise it searches, and reads the first few results in full because search engines
  return only short snippets. A page that refuses or takes too long keeps its snippet.
  After 12 seconds the backend goes on with the pages it has.

Links to the pages are listed under the reply and are saved with the conversation.

### What keeps fetching safe

A message can contain any address, and the backend usually runs on a network with other
private services. The fetcher in [`safefetch.rs`](../backend/src/safefetch.rs) is
therefore the only part of the backend that opens pages, and it refuses anything that
isn't public:

- Only `http` and `https` addresses on their default ports are opened, and none with a
  user name or password in them.
- Every address the host name resolves to is checked before connecting. Private,
  loopback, link-local, carrier-NAT and other non-public addresses are refused, including
  IPv4 addresses written as IPv6. The cloud metadata address `169.254.169.254` is one of
  them.
- The connection goes to the address that was checked, so a second DNS answer can't send
  it somewhere private.
- At most three redirects are followed, each after the same checks.
- Only HTML and plain text are read, and no more than `WEB_SEARCH_MAX_PAGE_KB` of it.

The [MCP server](../mcp/README.md#security) has no such guard.

## Images

ComfyUI makes all images, with a fixed workflow for each of the three tasks, so the chat
model you have picked doesn't matter. Before a render, the backend asks Ollama to unload
the chat model, because the two don't fit in memory together on a 24 GB machine.
Afterwards it asks ComfyUI to unload as well, so the first message after an image is
slower than usual.

One image is made at a time unless you raise `IMAGE_GEN_CONCURRENCY`. Stopping a render,
or closing the page, stops it in ComfyUI too.
