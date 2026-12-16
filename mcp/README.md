# chat-mcp

chat-mcp lets an AI agent make and edit images with the image tools of
[chat](../README.md). It is a small [MCP](https://modelcontextprotocol.io) server that
passes each request on to a running chat backend, which in turn needs ComfyUI
([setup](../documentation/configuration.md#companion-services)).

Run it in one of two ways:

- **On your own machine**, started by the MCP client and talking over stdin and stdout.
- **On a server**, so that several devices can use it over HTTP with a key.

You need Docker on an arm64 machine, or Rust to build it
(`cargo build -p chat-mcp --release`, which puts the binary at `target/release/chat-mcp`).

## Set it up on your machine

Replace `http://chat.lan:8080` with your chat backend's address, and set `BACKEND_KEY` in
your shell to the backend's `CHAT_MCP_API_KEY`.

### Claude Code

With the binary:

```sh
claude mcp add chat-image \
  --env CHAT_BACKEND_URL=http://chat.lan:8080 \
  --env CHAT_MCP_API_KEY=$BACKEND_KEY \
  -- /path/to/target/release/chat-mcp
```

With the container:

```sh
claude mcp add chat-image -- \
  docker run -i --rm \
    -e CHAT_MCP_TRANSPORT=stdio \
    -e CHAT_BACKEND_URL=http://chat.lan:8080 \
    -e CHAT_MCP_API_KEY=$BACKEND_KEY \
    ghcr.io/eetu/chat-mcp:main
```

Keep `-i`, because the client talks to the container through its stdin. The container
serves HTTP unless `CHAT_MCP_TRANSPORT` says otherwise.

### Claude Desktop

Add this to `~/Library/Application Support/Claude/claude_desktop_config.json` (macOS):

```json
{
  "mcpServers": {
    "chat-image": {
      "command": "docker",
      "args": [
        "run", "-i", "--rm",
        "-e", "CHAT_MCP_TRANSPORT=stdio",
        "-e", "CHAT_BACKEND_URL",
        "-e", "CHAT_MCP_API_KEY",
        "ghcr.io/eetu/chat-mcp:main"
      ],
      "env": {
        "CHAT_BACKEND_URL": "http://chat.lan:8080",
        "CHAT_MCP_API_KEY": "..."
      }
    }
  }
}
```

## Run it on a server

Choose a second key for the clients, such as the output of `openssl rand -hex 32`, and
set it as `SERVER_KEY`:

```sh
docker run --rm -p 8090:8090 \
  -e CHAT_BACKEND_URL=https://chat.example.com \
  -e CHAT_MCP_API_KEY=$BACKEND_KEY \
  -e CHAT_MCP_SERVER_KEY=$SERVER_KEY \
  ghcr.io/eetu/chat-mcp:main
```

To run the binary instead, set the same variables and `CHAT_MCP_TRANSPORT=http`.

Check that it answers, and that it turns away a client without the key:

```sh
curl -i http://localhost:8090/health   # 200, body: ok
curl -i http://localhost:8090/mcp      # 401
```

Put a reverse proxy with TLS in front, at for example `https://mcp.example.com`, and
turn response buffering off there, because results arrive as a stream. Then add it to
Claude Code:

```sh
claude mcp add --transport http chat-image https://mcp.example.com/mcp \
  --header "Authorization: Bearer $SERVER_KEY"
```

## Tools

| Tool | Model | What it does |
|---|---|---|
| `chat_txt2img` | Z-Image Turbo | Makes an image from a description |
| `chat_img2img` | Flux Kontext | Edits an image as instructed. More images can be added as references. |
| `chat_inpaint` | Flux Fill | Repaints the white part of a mask and keeps the black part |

| Parameter | Tools | Meaning |
|---|---|---|
| `prompt` | all | What to make or change |
| `images`, or `image` and `mask` | `chat_img2img`, or `chat_inpaint` | Base64, or the link or id of an earlier result. The first of `images` is the one that gets edited. |
| `steps` | all | Fewer is faster, more is better. The [defaults and ranges](../documentation/api.md#image-api) differ per tool. |
| `negative_prompt` | `chat_txt2img`, `chat_inpaint` | What to avoid |
| `inline` | all | `true` also returns the image itself |

A tool returns a link to the finished PNG rather than the image, because image data would
fill the agent's context. The link works without a key and expires after 30 minutes by
default ([setting](../documentation/configuration.md#image-settings)), so save what you
want to keep. An agent that needs to look at the result can pass `inline: true`, and one
that only wants to edit it further can pass the link to the next call.

Renders can take minutes. The server reports progress all the while, so that clients
which listen for it don't time out. Cancelling the call, or closing the client, stops the
render.

## Configuration

| Variable | Default | Purpose |
|---|---|---|
| `CHAT_BACKEND_URL` | required | The chat backend's address, not ComfyUI's |
| `CHAT_BACKEND_PUBLIC_URL` | `CHAT_BACKEND_URL` | Address used in links to finished images. Set it when people reach the backend at another address than this server does. |
| `CHAT_MCP_API_KEY` | unset | Key sent to the backend. Must equal the backend's `CHAT_MCP_API_KEY`, and can be left out only if that is unset too. |
| `CHAT_MCP_TRANSPORT` | `stdio`, or `http` in the container | How clients connect |
| `CHAT_MCP_SERVER_KEY` | unset | Key that clients must send over HTTP. **Unset lets everyone in.** |
| `PORT` | `8090` | HTTP port |
| `CHAT_MCP_BIND` | `0.0.0.0` | HTTP listen address |
| `CHAT_MCP_MOUNT_PATH` | `/mcp` | HTTP path of the MCP service |
| `RUST_LOG` | `chat_mcp=info` | Log filter. Logs go to stderr. |

## Security

- **Set `CHAT_MCP_SERVER_KEY` wherever others can reach the port.** Without it the server
  accepts every request and logs a warning at startup. Leave it unset only on a network
  you trust, or when the server listens on `127.0.0.1` or behind another login.
- Make the key long and random, at least 32 bytes, because nothing limits how often
  someone can guess.
- Use TLS for HTTP, because the key travels in a header.
- Use different values for the two keys, so that a leaked client key doesn't open the
  backend.
- Give the key only to clients you trust with your network. The server downloads any
  `http` or `https` address it gets as an image, including private ones.
- Add a rate limit in the reverse proxy if the server is on the public internet. Without
  one, a client can fill the render queue, which handles one image at a time by default.
- `/health` needs no key.
- Pages in a browser can't call the server, because it sends no CORS headers.
