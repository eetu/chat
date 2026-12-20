# royale with chat

A small, self-hosted chat UI for the models you run with [Ollama](https://ollama.com).
Each person signs in to their own conversations, and the page stays out of the way of
them.

![The start page: past conversations in the sidebar, and one message box with a model picker](documentation/screenshots/main.png)

## What you can do with it

- **Chat with any model Ollama serves.** Replies stream in with code, maths, Mermaid
  diagrams and [charts](documentation/how-it-works.md#charts-and-diagrams) drawn, and ⌘K
  (or Ctrl+K) searches every message you have sent or received.
- **Ask about your documents.** Upload text, Markdown or PDF files, and replies name the
  ones they drew on.
- **Let it read the web.** Turn on search for a message and the answer cites live pages.
  No API key is needed, and the model doesn't have to support tools.
- **Make and edit images.** Describe one, restyle a photo, or paint over the part you
  want changed.
- **Talk and listen.** Dictate messages, and have replies read aloud.
- **Share the image tools with an agent.** An [MCP server](mcp/README.md) offers them to
  Claude Code and other clients.

Only Ollama is required. Images, dictation and reading aloud each use a service that you
run next to it, and their buttons stay hidden until you
[set it up](documentation/configuration.md#companion-services).

**Old conversations are deleted.** By default one goes after 30 days without a new
message. [Change that](documentation/configuration.md#storage-and-retention) before you
rely on it as an archive.

## Try it

You need Rust, Node 24 with Yarn, and Ollama running with at least one model pulled.

```sh
cp backend/.env.example backend/.env
openssl rand -hex 64
```

Put the second command's output in `SESSION_KEY` in `backend/.env`, because sign-in
fails at random while it is empty. If Ollama runs on another machine, set `OLLAMA_URL`
too. Then start the backend and the frontend in two terminals:

```sh
cd backend
cargo run
```

```sh
cd frontend
yarn install
yarn dev
```

Open http://localhost:5173. The example configuration signs everyone in as the user
`dev` without a password, so use it only on your own machine.

## Run it for others

CI publishes `ghcr.io/eetu/chat:main` for arm64. The container listens on port 8080 and
keeps its database in `/data`, which must be writable by user 1000. Read
[what to set before others can reach it](documentation/configuration.md#before-others-can-reach-it)
first, because the defaults are not safe on a shared network.

## More

- [Configuration](documentation/configuration.md): sign-in, companion services and every
  setting
- [How it works](documentation/how-it-works.md): what happens to your documents, your
  voice and the pages it fetches
- [HTTP API](documentation/api.md)
- [CLAUDE.md](CLAUDE.md): how the code is organised, and how to work on it
