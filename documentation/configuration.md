# Configuration

The backend reads its settings from environment variables when it starts, and from
`backend/.env` if that file exists. [`backend/.env.example`](../backend/.env.example) is
a starting point for local use.

The MCP server has [its own settings](../mcp/README.md#configuration).

## Before others can reach it

Three defaults are only safe on your own machine:

- **Set `SESSION_KEY`.** Generate one with `openssl rand -hex 64`. If the variable is
  missing, sessions are encrypted with a key made of zeros, so anyone can forge a
  session for any user. If it is empty or too short, each worker thread makes up a key
  of its own, so signed-in people get signed out at random.
- **Turn `DEV_AUTH` off.** With `DEV_AUTH=1` anyone can sign in under any name, without
  a password. Setting up OIDC doesn't turn it off, because chat falls back to it
  whenever the OIDC provider can't be reached.
- **Set `CHAT_MCP_API_KEY`.** While it is unset, the [image API](api.md#image-api)
  accepts requests from anyone who can reach the port. The backend logs a warning when
  it starts this way.

## Sign-in

| Variable | Default | Purpose |
|---|---|---|
| `SESSION_KEY` | insecure, see above | Key that encrypts session cookies, at least 64 bytes as hex |
| `OIDC_ISSUER` | unset | Issuer URL, e.g. `https://kanidm.lan/oauth2/openid/chat` |
| `OIDC_CLIENT_ID` | unset | Client id registered with the provider |
| `OIDC_CLIENT_SECRET` | unset | Client secret |
| `OIDC_REDIRECT_URL` | unset | Public callback URL, e.g. `https://chat.lan/auth/callback` |
| `DEV_AUTH` | `0` | `1` signs anyone in without a password, for local work |

OIDC is used when all four `OIDC_*` variables are set. It was built against
[kanidm](https://kanidm.com), and asks for the `openid` and `profile` scopes. If the
provider is down when chat starts, chat connects once it is back, without a restart.

With `DEV_AUTH=1`, sign-in uses the name `dev`. Open `/auth/login?username=foo` to
become someone else, which helps when you test with several users.

## Models

chat talks to any OpenAI-compatible (`/v1/*`) LLM server (oMLX, Ollama, vLLM, etc.),
to Anthropic's Messages API (`/v1/messages`), or to both side-by-side in the same
model picker. `OLLAMA_URL` and `OLLAMA_MODEL` remain supported as aliases for `LLM_URL`
and `LLM_MODEL`.

| Variable | Default | Purpose |
|---|---|---|
| `LLM_URL` | `http://localhost:11434` (unset if only `ANTHROPIC_API_KEY` is set) | OpenAI-compatible upstream base URL (with or without `/v1`). Falls back to `OLLAMA_URL`. |
| `LLM_API_KEY` | unset | Optional Bearer token sent to the OpenAI-compatible upstream |
| `ANTHROPIC_API_KEY` | unset | Anthropic API key. Enables Claude models via `/v1/messages`, standalone or alongside `LLM_URL`. |
| `ANTHROPIC_URL` | `https://api.anthropic.com` | Anthropic API base URL (override for proxies or compatible gateways) |
| `ANTHROPIC_MODELS` | unset | Optional comma-separated Claude model IDs. When unset, discovered via `GET /v1/models`. |
| `ANTHROPIC_MAX_TOKENS` | `8192` | `max_tokens` passed to Anthropic `/v1/messages` |
| `LLM_MODEL` | unset | Use this model for every chat, whatever the user picks. Falls back to `OLLAMA_MODEL`. |
| `LLM_EVICT_MODE` | `auto` | How to unload local models before ComfyUI runs or on model switch: `auto` (oMLX then Ollama), `omlx`, `ollama`, or `none` |
| `LLM_VISION_MODELS` | unset | Comma-separated substrings (or `*`) marking vision-capable models when `/v1/models` does not report capabilities |

## Companion services

Each feature appears in the UI once its variable is set. chat doesn't check that the
service answers, so set the variable only when it does.

| Variable | Feature | What the service must offer |
|---|---|---|
| `COMFYUI_URL` | Images | [ComfyUI](https://github.com/comfyanonymous/ComfyUI) with the files below |
| `WHISPER_URL` | Dictation | [whisper.cpp](https://github.com/ggml-org/whisper.cpp)'s server, with WAV uploads at `/inference` |
| `PIPER_URL` | Reading aloud | A [Piper](https://github.com/OHF-Voice/piper1-gpl) server that takes `POST /?format=opus` and lists its voices at `/voices` |

[mini](https://github.com/eetu/mini) sets all three up on a Mac mini, including the
model files and the Piper server that chat expects.

### What ComfyUI needs

The image workflows are fixed and load their models by file name. They need the
[ComfyUI-GGUF](https://github.com/city96/ComfyUI-GGUF) nodes and these files:

| Task | Model | Files |
|---|---|---|
| Text to image | Z-Image Turbo | `z-image-turbo-Q8_0.gguf`, `Qwen3-4B-UD-Q5_K_XL.gguf`, `ae.safetensors` |
| Edit from reference images | Flux Kontext | `flux1-kontext-dev-Q6_K.gguf`, `Hyper-FLUX.1-dev-8steps-lora.safetensors`, `clip_l.safetensors`, `t5-v1_1-xxl-encoder-Q5_K_M.gguf`, `ae.safetensors` |
| Repaint a masked area | Flux Fill | `flux1-fill-dev-Q6_K.gguf`, `clip_l.safetensors`, `t5-v1_1-xxl-encoder-Q5_K_M.gguf`, `ae.safetensors` |

Previews during a render appear only if ComfyUI was started with `--preview-method`.

### Image settings

| Variable | Default | Purpose |
|---|---|---|
| `PROMPT_REFINER_MODEL` | unset | Chat model that expands a short image prompt, in a style the user picks |
| `IMAGE_GEN_CONCURRENCY` | `1` | Images rendered at the same time. Memory is the limit on Apple Silicon. |
| `CHAT_MCP_API_KEY` | unset | Bearer token for the image API that the MCP server uses |
| `CHAT_IMAGE_BUFFER_TTL_SECS` | `1800` | How long an image made through that API can be fetched |
| `CHAT_IMAGE_BUFFER_LIMIT` | `64` | Images kept for fetching. The oldest goes first. |

## MCP servers (tools)

chat can connect to Streamable HTTP MCP servers (such as a knowledge base) and expose
their tools to OpenAI-compatible and Anthropic models during chat turns. Users can also
add their own custom MCP servers in **Settings**.

| Variable | Default | Purpose |
|---|---|---|
| `MCP_SERVERS` | unset | JSON array of org-wide MCP servers: `[{ "id", "name", "url", "auth": "none"\|"bearer"\|"oauth", "bearer_token"?, "default_enabled"? }]` |
| `MCP_ALLOW_PRIVATE_URLS` | `0` | `1` allows user-added custom MCP URLs to resolve to private/LAN addresses (org servers in `MCP_SERVERS` are always allowed) |
| `PUBLIC_URL` | origin of `OIDC_REDIRECT_URL` | Public origin (`https://chat.example`) used to construct `/api/mcp/oauth/callback` for MCP OAuth 2.1 |

## Documents

Documents are available when the LLM upstream exposes at least one embedding model, and
each user picks one in the settings page when uploading.

| Variable | Default | Purpose |
|---|---|---|
| `EMBEDDING_MODEL` | unset | Embedding model for uploads that don't name one, such as those made through the API |
| `RAG_TOP_K` | `4` | Passages added to each message |
| `MAX_DOCUMENT_MB` | `10` | Largest upload |

## Web search

Search is off by default because it reaches the internet from this host's IP address.
Queries go to mwmbl, Bing (RSS), Google News, Hacker News, Wikipedia, Stack Exchange,
GitHub, Wiby and DuckDuckGo's instant answers.

| Variable | Default | Purpose |
|---|---|---|
| `WEB_SEARCH_ENABLED` | `0` | `1` shows the search button next to the message box |
| `WEB_SEARCH_MAX_RESULTS` | `8` | Results given to the model per message, at most 25 |
| `WEB_SEARCH_FETCH_COUNT` | `3` | How many of those are read in full. The rest contribute a snippet. Raising it costs memory rather than time. |
| `WEB_SEARCH_MAX_PAGE_KB` | `512` | Largest page that is read |
| `WEB_SEARCH_QUERY_MODEL` | the turn's model | Model that turns the message into a search query: a follow-up ("what about the second one?") into a full one, "draw a graph of X" into X. Name a different model only if it fits in memory beside the chat model. If the rewrite fails, the message is searched as written. |
| `WEB_SEARCH_ALLOW_SCRAPERS` | `0` | `1` also scrapes Google, Bing and DuckDuckGo result pages, which breaks their terms of service and leads to CAPTCHAs |
| `WEB_SEARCH_EXCLUDE_BACKENDS` | `marginalia` | Comma-separated search engines to skip. Set it to an empty string to skip none. |

### When search gets slow

Every search waits for all the engines to answer, so one that hangs delays them all.
`marginalia` is skipped by default because its public endpoint stopped answering and
added 60 seconds to each search. chat gives up on a search after 20 seconds.

To find a slow engine, run the backend with `RUST_LOG=daedra=debug`, compare the time at
which each one finishes, and add the slow one to `WEB_SEARCH_EXCLUDE_BACKENDS`.

## Storage and retention

| Variable | Default | Purpose |
|---|---|---|
| `CHAT_DB_PATH` | `chat.db` | SQLite file, relative to the working directory. The container uses `/data/chat.db`. |
| `CHAT_TTL_DAYS` | `30` | Delete a conversation this many days after its last message |

An hourly job deletes old conversations with their messages and images, and they can't
be recovered. **`CHAT_TTL_DAYS=0` deletes every conversation within the hour.** To keep
everything, set a large number such as `36500`.

## Limits

| Variable | Default | Purpose |
|---|---|---|
| `CHAT_RATE_PER_MIN` | `60` | Requests per user per minute, counting messages, uploads, dictation and reading aloud. `0` removes the limit. |
| `AUTH_RATE_PER_MIN` | `20` | Sign-in requests per IP address per minute. `0` removes the limit. |

The sign-in limit counts the address that connects to the backend. Behind a reverse
proxy that is the proxy's address, so all users share one limit.

## Server

| Variable | Default | Purpose |
|---|---|---|
| `PORT` | `8080` | Port to listen on, on every interface |
| `STATIC_DIR` | `../frontend/dist` | The built frontend. The container sets this. |
| `RUST_LOG` | `info` | Log filter, e.g. `info,chat_backend=debug` |
