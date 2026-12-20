# HTTP API

The frontend uses this API, and so can a script. Apart from `/status`, `/auth/*` and the
[image API](#image-api), every route needs the session cookie that signing in sets, and
returns `401` without it. Each user reaches only their own data.

## Status and sign-in

| Route | Result |
|---|---|
| `GET /status` | What is configured and reachable, see below |
| `GET /auth/login` | Starts sign-in. `?next=/path` is where the browser goes afterwards, and `?username=` picks the user when `DEV_AUTH=1`. |
| `GET /auth/callback` | Where the OIDC provider sends the browser back |
| `POST /auth/logout` | Ends the session |
| `GET /api/me` | `{ sub, username }` |
| `DELETE /api/me` | Deletes the account with all its conversations, images and documents. There is no undo. |

`/status` answers `200` even when something is wrong, so a health check should read the
fields:

| Field | True when |
|---|---|
| `upstream` | LLM upstream answers `/v1/models` |
| `model_locked` | `LLM_MODEL` (or `OLLAMA_MODEL`) is set |
| `oidc_configured`, `oidc_ready` | OIDC is set up, and its provider has been reached |
| `refiner_available` | `PROMPT_REFINER_MODEL` is set |
| `img2img_available` | `COMFYUI_URL` is set. This covers all image generation. |
| `voice_in_available`, `voice_out_available` | `WHISPER_URL` or `PIPER_URL` is set |
| `rag_available` | LLM upstream exposes an embedding model |
| `web_search_available` | `WEB_SEARCH_ENABLED` is on |

A last field, `auth`, is `dev`, `oidc` or `none`.

## Models, voices and personas

| Route | Result |
|---|---|
| `GET /api/models` | Installed chat-capable models from `/v1/models` |
| `GET /api/models/caps?model=…` | `{ vision, tools, chat, capabilities, families }` |
| `GET /api/embedding-models` | Installed models that can embed documents |
| `GET /api/voices` | Piper's voices |
| `GET /api/personas` | Styles for the image prompt refiner |

## Conversations

| Route | Result |
|---|---|
| `GET /api/conversations` | All conversations, most recently active first |
| `POST /api/conversations` | Creates one from `{ title?, model? }` |
| `PATCH /api/conversations/{id}` | Renames it with `{ title }`, at most 120 characters |
| `DELETE /api/conversations/{id}` | Deletes it |
| `GET /api/conversations/{id}/messages` | Its messages |
| `DELETE /api/conversations/{id}/messages/{msg_id}` | Deletes that message **and every later one** |
| `POST /api/conversations/{id}/messages/{msg_id}/cancel` | Stops an image that is still being made |
| `GET /api/conversations/{id}/messages/{msg_id}/image/{idx}` | An attached or generated image |
| `GET /api/conversations/{id}/messages/{msg_id}/mask` | The mask drawn for a repaint |
| `GET /api/search?q=…` | Messages that match, with snippets. `limit` is 20 by default and at most 50. |

## Documents

| Route | Result |
|---|---|
| `GET /api/documents` | Uploaded documents |
| `POST /api/documents` | Uploads one from `{ name, content_b64, mime?, model? }`. Accepts UTF-8 text, Markdown and PDF. |
| `DELETE /api/documents/{id}` | Deletes it |

## Chat

`POST /api/chat` sends a message and streams the reply as server-sent events. The body
may be at most 3 MB.

| Field | Meaning |
|---|---|
| `conv_id`, `content` | The conversation and the message. Both are required. |
| `model` | Ollama model. The conversation remembers it. |
| `images` | Base64 images, without a `data:` prefix |
| `web_search` | Search the web first. Ignored for images. |
| `mcp_servers` | Array of connected MCP server IDs to enable for this turn. Ignored for images. |
| `mode` | `chat` (default) or `image` |
| `retry_assistant_id` | Delete this reply and everything after it, then answer again |
| `regenerate_from_user` | Delete everything after this user message, then answer it again |

These apply only when `mode` is `image`:

| Field | Meaning |
|---|---|
| `sub_mode` | `txt2img`, `img2img` or `inpaint`. Worked out from `images` and `mask` if left out. |
| `mask` | The area to repaint, as a base64 image the size of the one in `images`. White is repainted and black is kept. |
| `negative` | What to avoid. Has no effect when editing from reference images. |
| `refine` | Let the refiner rewrite the prompt. On by default when a refiner is configured. |
| `persona` | The refiner's style, from `/api/personas` |

The stream carries these events:

| Event | Data |
|---|---|
| `delta` | The next piece of the reply, as plain text rather than JSON |
| `context` | `{ sources: [{ kind, name, score?, url? }] }`, where `kind` is `doc` or `web` |
| `tool_call` | `{ id, server_id, server_name, tool, arguments, read_only, destructive }` |
| `tool_confirm` | `{ confirm_id, call_id, server_name, tool, arguments, destructive }`: non-read-only tool waiting for `POST /api/chat/tool-confirm/{confirm_id}` |
| `tool_result` | `{ id, server_name, tool, ok, denied?, preview? }` |
| `stats` | `{ tokens, prompt_tokens, tokens_per_sec }` |
| `queued` | `{ ahead? }`: the image is waiting for the GPU |
| `progress` | `{ value, max }`: rendering steps |
| `preview` | `{ mime, b64 }`: the image so far |
| `done` | `{ conv_id }` |
| `error` | `{ message }` |

## MCP servers (client)

| Route | Result |
|---|---|
| `GET /api/mcp/servers` | Org-configured and user-defined MCP servers with OAuth connection status |
| `POST /api/mcp/servers` | Adds a custom user MCP server `{ name, url, auth_type, bearer_token? }` |
| `PATCH /api/mcp/servers/{id}` | Updates a custom user MCP server |
| `DELETE /api/mcp/servers/{id}` | Deletes a custom user MCP server and its stored OAuth token |
| `POST /api/mcp/servers/{id}/test` | Connects (`initialize` + `tools/list`) and returns discovered tools |
| `GET /api/mcp/servers/{id}/oauth/start` | Starts MCP OAuth 2.1 + PKCE and redirects to the server's authorization endpoint |
| `GET /api/mcp/oauth/callback` | Completes MCP OAuth 2.1 code exchange and stores encrypted tokens |
| `POST /api/mcp/servers/{id}/disconnect` | Removes stored OAuth tokens for this server |
| `POST /api/chat/tool-confirm/{id}` | `{ approve: true\|false }` to approve or deny a paused write tool call |

## Voice

| Route | Result |
|---|---|
| `POST /api/transcribe?lang=…` | Takes audio of up to 16 MB as the body and returns `{ text }`. whisper.cpp reads only WAV unless its server was started with `--convert`. |
| `POST /api/tts` | Takes `{ text, voice? }` and streams audio in the format Piper returns. Text after 8,000 characters is cut off. |

## Image API

The [MCP server](../mcp/README.md) uses these routes. They take
`Authorization: Bearer $CHAT_MCP_API_KEY` instead of a session, belong to no user, and
store nothing in the database. **If `CHAT_MCP_API_KEY` is unset, they accept every
request.**

| Route | Body |
|---|---|
| `POST /api/v1/txt2img` | `{ prompt, negative_prompt?, steps? }` |
| `POST /api/v1/img2img` | `{ prompt, images, steps? }` |
| `POST /api/v1/inpaint` | `{ prompt, image, mask, negative_prompt?, steps? }` |
| `GET /api/v1/images/{uuid}.png` | None. Returns the finished image. |

| Route | Default `steps` | Range |
|---|---|---|
| `txt2img` | 8 | 4–12 |
| `img2img` | 8 | 4–20 |
| `inpaint` | 20 | 4–40 |

The three `POST` routes stream `queued`, `progress`, `preview`, `error` and `done` events.
`done` carries `{ image_b64, uuid }`. Bodies may be at most 12 MB.

Fetching a finished image needs no token, so anyone with the link can open it until it
expires, which takes 30 minutes by default.
