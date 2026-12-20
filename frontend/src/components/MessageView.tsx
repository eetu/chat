import { type Theme, useTheme } from "@emotion/react";
import { useEffect, useRef, useState } from "react";
import useSWR from "swr";

import { api, imageUrl, type Message, maskUrl, type Source, type ToolActivity } from "../api";
import { markdownToSpeech, normalizeVoices, pickVoice, readVoiceOverride } from "../tts";
import Markdown from "./Markdown";
import TypingIndicator from "./TypingIndicator";

type DisplayMessage = Pick<Message, "role" | "content" | "sources"> & {
  id?: number;
  /** Optimistic-state base64 for messages not yet persisted. */
  images?: string[];
  /** Number of persisted attachments — load via `imageUrl(...)`. */
  image_count?: number;
  /** True when this row has an inpaint mask attached — drives the
   * red mask-overlay on user inpaint turns. */
  has_mask?: boolean;
  status?: "done" | "pending" | "error";
  /** Live sampler progress, fed from the SSE stream while a ComfyUI
   * img2img job is churning. */
  progress?: { value: number; max: number };
  /** Live preview frame (data URL) from ComfyUI's WebSocket. Only
   * meaningful while the row is pending. */
  previewDataUrl?: string;
  /** Image-mode only: backend is waiting on the image-gen semaphore.
   * Drives the queued state on the pending placeholder. */
  queued?: boolean;
  /** Image-mode only: jobs ahead of ours in the shared ComfyUI queue. */
  queuedAhead?: number;
  /** End-of-turn token / TPS stats from the live stream. Not persisted
   * server-side; only present on the most recent assistant turn this
   * session. */
  stats?: { tokens: number; prompt_tokens: number; tokens_per_sec: number };
  /** MCP tool invocations executed during this turn (in-memory for the
   * current session). */
  toolCalls?: ToolActivity[];
};

type Props = {
  msg: DisplayMessage;
  convId?: string;
  onDeleteFrom?: (id: number) => void;
  onRegenerate?: (id: number) => void;
  /** Regenerate the assistant reply for THIS user message — trims
   * everything after the user row and re-streams. Wired only on user
   * rows. Covers the case where the user stopped before any reply. */
  onRegenerateFromUser?: (id: number) => void;
  /** Click handler that pre-fills the composer with an existing generated
   * image and flips it into img2img mode. Wired only on assistant rows
   * with at least one rendered image. */
  onRemix?: (src: string) => void;
  /** Open a MaskEditor against an existing generated image so the user
   * can repaint a region of it. The handler is expected to pair the
   * base image + drawn mask back into the composer with inpaint mode.
   * Wired only on assistant rows with at least one rendered image. */
  onInpaint?: (src: string) => void;
  /** Edit + resend a past user message — truncates the thread from this
   * row and re-runs generation with the new content. Wired only on
   * user rows. */
  onEdit?: (id: number, newContent: string) => void;
  /** Whether the server has a TTS backend wired up. Drives the
   * read-aloud button on assistant messages. */
  ttsAvailable?: boolean;
  /** Content of the most recent user turn before this row. Fed into
   * the TTS voice picker — the user's own input is the most reliable
   * language signal, more so than an assistant reply that may switch
   * language at will. */
  priorUserContent?: string;
  busy?: boolean;
};

// Optimistic data URL for pre-persistence base64. Concrete MIME so
// macOS clipboard accepts the Blob — `image/*` wildcards leave
// `blob.type` empty and the ClipboardItem silently fails.
const pngDataUrl = (s: string) => (s.startsWith("data:") ? s : `data:image/png;base64,${s}`);

type ImageRef = { src: string; isUrl: boolean };

const collectImageRefs = (msg: DisplayMessage, convId?: string): ImageRef[] => {
  if (msg.images && msg.images.length > 0) {
    return msg.images.map((s) => ({ src: pngDataUrl(s), isUrl: false }));
  }
  if (convId && typeof msg.id === "number" && msg.image_count && msg.image_count > 0) {
    return Array.from({ length: msg.image_count }, (_, idx) => ({
      src: imageUrl(convId, msg.id!, idx),
      isUrl: true,
    }));
  }
  return [];
};

/**
 * Image with a skeleton placeholder shown until the actual bytes load.
 * Holds an explicit aspect ratio so the layout doesn't jump when the
 * image swaps in. Most generated images are 1024×1024, so a square
 * default fits well; user uploads usually crop to a square thumbnail.
 */
const ChatImage = ({
  image,
  variant,
  onClick,
  maskSrc,
}: {
  image: ImageRef;
  variant: "user" | "assistant";
  onClick?: () => void;
  /** When present, overlays a translucent red layer clipped to the
   * mask's white pixels — so user inpaint turns visually surface the
   * region that was repainted, without an extra trip into the editor. */
  maskSrc?: string;
}) => {
  const theme = useTheme();
  const [loaded, setLoaded] = useState(false);
  const [errored, setErrored] = useState(false);
  const isUser = variant === "user";
  return (
    <div
      onClick={onClick}
      title={onClick ? "open full size" : undefined}
      css={{
        position: "relative",
        overflow: "hidden",
        borderRadius: theme.border.radius,
        border: `1px solid ${theme.colors.border}`,
        background: theme.colors.background.light,
        cursor: onClick ? "zoom-in" : "default",
        ...(isUser
          ? { width: 220, height: 220 }
          : {
              maxWidth: 480,
              width: "100%",
              aspectRatio: "1 / 1",
            }),
      }}
    >
      {!loaded && !errored && (
        <div
          aria-hidden
          css={{
            position: "absolute",
            inset: 0,
            background: `linear-gradient(90deg, ${theme.colors.background.light} 0%, ${theme.colors.background.main} 50%, ${theme.colors.background.light} 100%)`,
            backgroundSize: "200% 100%",
            animation: "chat-shimmer 1.4s ease-in-out infinite",
            "@keyframes chat-shimmer": {
              "0%": { backgroundPosition: "200% 0" },
              "100%": { backgroundPosition: "-200% 0" },
            },
          }}
        />
      )}
      {errored && (
        <div
          css={{
            position: "absolute",
            inset: 0,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            color: theme.colors.text.muted,
            ...theme.typography.caption,
          }}
        >
          image unavailable
        </div>
      )}
      <img
        src={image.src}
        alt=""
        loading="lazy"
        onLoad={() => setLoaded(true)}
        onError={() => setErrored(true)}
        css={{
          display: "block",
          width: "100%",
          height: "100%",
          objectFit: isUser ? "cover" : "contain",
          opacity: loaded ? 1 : 0,
          transition: "opacity 180ms ease",
        }}
      />
      {maskSrc && (
        // The mask PNG is opaque white-on-opaque-black (alpha=255
        // everywhere). The CSS default `mask-mode: match-source`
        // would read that alpha and paint red over the whole image,
        // since both the white and black regions are alpha-opaque.
        // Switch to luminance so brightness drives the clip — white
        // shows the red, black hides it. `-webkit-mask-source-type`
        // covers Safari before the unprefixed property landed.
        <div
          aria-hidden
          css={{
            position: "absolute",
            inset: 0,
            background: "rgba(255, 56, 56, 0.45)",
            WebkitMaskImage: `url(${maskSrc})`,
            maskImage: `url(${maskSrc})`,
            WebkitMaskSize: "100% 100%",
            maskSize: "100% 100%",
            WebkitMaskRepeat: "no-repeat",
            maskRepeat: "no-repeat",
            maskMode: "luminance",
            WebkitMaskSourceType: "luminance",
            pointerEvents: "none",
          }}
        />
      )}
    </div>
  );
};

/**
 * In-app full-screen viewer. Renders a fixed overlay with the image
 * centered, a close button in the top-left, and ESC + backdrop + button
 * all dismiss. Avoids `window.open` because mobile home-screen PWAs
 * don't have browser chrome, leaving the user stuck on a new tab with
 * no back affordance.
 */
const Lightbox = ({ src, onClose }: { src: string; onClose: () => void }) => {
  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    // Lock body scroll so the underlying conversation doesn't move
    // while the viewer is open.
    const prevOverflow = document.body.style.overflow;
    document.body.style.overflow = "hidden";
    return () => {
      window.removeEventListener("keydown", onKey);
      document.body.style.overflow = prevOverflow;
    };
  }, [onClose]);
  return (
    <div
      role="dialog"
      aria-modal="true"
      onClick={onClose}
      css={{
        position: "fixed",
        inset: 0,
        zIndex: 100,
        background: "rgba(0, 0, 0, 0.92)",
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        padding: 16,
        // Respect notches / status bar on home-screen PWAs.
        paddingTop: "calc(env(safe-area-inset-top, 0px) + 16px)",
        paddingBottom: "calc(env(safe-area-inset-bottom, 0px) + 16px)",
      }}
    >
      <button
        type="button"
        aria-label="close preview"
        onClick={(e) => {
          e.stopPropagation();
          onClose();
        }}
        css={{
          position: "absolute",
          top: "calc(env(safe-area-inset-top, 0px) + 12px)",
          left: 12,
          width: 40,
          height: 40,
          borderRadius: "50%",
          border: "none",
          background: "rgba(255, 255, 255, 0.16)",
          color: "#fff",
          cursor: "pointer",
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          backdropFilter: "blur(6px)",
          WebkitBackdropFilter: "blur(6px)",
        }}
      >
        <span className="material-symbols-outlined" css={{ fontSize: 22 }}>
          close
        </span>
      </button>
      <img
        src={src}
        alt=""
        onClick={(e) => e.stopPropagation()}
        css={{
          maxWidth: "100%",
          maxHeight: "100%",
          objectFit: "contain",
          borderRadius: 4,
        }}
      />
    </div>
  );
};

const MessageView = ({
  msg,
  convId,
  onDeleteFrom,
  onRegenerate,
  onRegenerateFromUser,
  onRemix,
  onInpaint,
  onEdit,
  ttsAvailable,
  priorUserContent,
  busy,
}: Props) => {
  const theme = useTheme();
  const isUser = msg.role === "user";
  const refs = collectImageRefs(msg, convId);
  // Single lightbox source shared across the user and assistant image
  // rows in this message — only one can be open at a time per bubble.
  const [lightboxSrc, setLightboxSrc] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);

  const lightbox = lightboxSrc && (
    <Lightbox src={lightboxSrc} onClose={() => setLightboxSrc(null)} />
  );

  if (isUser) {
    const userHasContent = !!msg.content;
    const userHasImages = refs.length > 0;
    const userShowActions = (userHasContent || userHasImages) && !editing;
    return (
      <div
        data-msg-id={typeof msg.id === "number" ? msg.id : undefined}
        css={{
          display: "flex",
          flexDirection: "column",
          alignItems: "flex-end",
          marginBottom: 18,
          gap: 6,
          "& .message-actions": {
            opacity: 0,
            transition: "opacity 120ms ease",
          },
          "&:hover .message-actions, &:focus-within .message-actions": {
            opacity: 1,
          },
          "@media (hover: none)": {
            "& .message-actions": { opacity: 1 },
          },
        }}
      >
        {userHasImages && (
          <div
            css={{
              display: "flex",
              gap: 6,
              flexWrap: "wrap",
              justifyContent: "flex-end",
              maxWidth: "78%",
            }}
          >
            {refs.map((ref, idx) => (
              <ChatImage
                key={ref.src}
                image={ref}
                variant="user"
                onClick={() => setLightboxSrc(ref.src)}
                // The inpaint mask lives on the user row alongside its
                // single base image — only paint the overlay on the
                // first ref (index 0), since Flux Fill rejects multi-
                // image inpaint anyway and storage stores one mask per
                // row regardless.
                maskSrc={
                  idx === 0 && msg.has_mask && convId && typeof msg.id === "number"
                    ? maskUrl(convId, msg.id)
                    : undefined
                }
              />
            ))}
          </div>
        )}
        {editing && onEdit && typeof msg.id === "number" ? (
          <UserMessageEditor
            initial={msg.content}
            onSave={(next) => {
              setEditing(false);
              onEdit(msg.id!, next);
            }}
            onCancel={() => setEditing(false)}
          />
        ) : (
          userHasContent && (
            <div
              css={{
                maxWidth: "78%",
                padding: "10px 14px",
                borderRadius: theme.border.radius,
                background: theme.colors.activity.onSoft,
                color: theme.colors.text.main,
                wordBreak: "break-word",
                whiteSpace: "pre-wrap",
                ...theme.typography.body1,
              }}
            >
              {msg.content}
            </div>
          )
        )}
        {userShowActions && (
          <MessageActions
            msg={msg}
            refs={refs}
            onDeleteFrom={onDeleteFrom}
            onEdit={onEdit ? () => setEditing(true) : undefined}
            onRegenerateFromUser={onRegenerateFromUser}
            busy={busy}
          />
        )}
        {lightbox}
      </div>
    );
  }

  const hasImages = refs.length > 0;
  const hasContent = !!msg.content;
  const isPending = msg.status === "pending";
  const isError = msg.status === "error";

  const showActions = !isPending && !isError && (hasContent || hasImages);

  return (
    <div
      data-msg-id={typeof msg.id === "number" ? msg.id : undefined}
      css={{
        marginBottom: 22,
        wordBreak: "break-word",
        color: theme.colors.text.main,
        display: "flex",
        flexDirection: "column",
        gap: 8,
        "& .message-actions": {
          opacity: 0,
          transition: "opacity 120ms ease",
        },
        "&:hover .message-actions, &:focus-within .message-actions": {
          opacity: 1,
        },
        "@media (hover: none)": {
          "& .message-actions": { opacity: 1 },
        },
      }}
    >
      {hasImages && (
        <div
          css={{
            display: "flex",
            gap: 6,
            flexWrap: "wrap",
          }}
        >
          {refs.map((ref) => (
            <ChatImage
              key={ref.src}
              image={ref}
              variant="assistant"
              onClick={() => setLightboxSrc(ref.src)}
            />
          ))}
        </div>
      )}
      {isPending && !hasImages && (
        <ImageGenPlaceholder
          progress={msg.progress}
          previewDataUrl={msg.previewDataUrl}
          queued={msg.queued}
          queuedAhead={msg.queuedAhead}
        />
      )}
      {isError && !hasContent && (
        <div
          css={{
            ...theme.typography.caption,
            color: theme.colors.error,
            fontStyle: "italic",
          }}
        >
          generation failed
        </div>
      )}
      {msg.toolCalls && msg.toolCalls.length > 0 && (
        <ToolCallsBlock calls={msg.toolCalls} theme={theme} />
      )}
      {hasContent &&
        (isError ? (
          <div
            css={{
              ...theme.typography.caption,
              color: theme.colors.error,
              fontStyle: "italic",
            }}
          >
            {msg.content}
          </div>
        ) : hasImages ? (
          <CollapsibleCaption text={msg.content} />
        ) : (
          <Markdown>{msg.content}</Markdown>
        ))}
      {msg.sources && msg.sources.length > 0 && <SourcesChip sources={msg.sources} theme={theme} />}
      {isError && (
        <ErrorActions
          msg={msg}
          onRegenerate={onRegenerate}
          onDeleteFrom={onDeleteFrom}
          busy={busy}
        />
      )}
      {!hasContent &&
        !hasImages &&
        !isPending &&
        !isError &&
        (!msg.toolCalls || msg.toolCalls.length === 0) && <TypingIndicator />}
      {showActions && (
        <MessageActions
          msg={msg}
          refs={refs}
          onDeleteFrom={onDeleteFrom}
          onRegenerate={onRegenerate}
          onRemix={onRemix}
          onInpaint={onInpaint}
          ttsAvailable={ttsAvailable}
          priorUserContent={priorUserContent}
          busy={busy}
        />
      )}
      {lightbox}
    </div>
  );
};

const ToolCallsBlock = ({ calls, theme }: { calls: ToolActivity[]; theme: Theme }) => {
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [responding, setResponding] = useState<Record<string, boolean>>({});

  const respond = async (confirmId: string, approve: boolean) => {
    setResponding((prev) => ({ ...prev, [confirmId]: true }));
    try {
      await api.confirmToolCall(confirmId, approve);
    } catch (e) {
      console.error("tool confirm failed", e);
    } finally {
      setResponding((prev) => ({ ...prev, [confirmId]: false }));
    }
  };

  return (
    <div css={{ display: "flex", flexDirection: "column", gap: 6, marginBottom: 4 }}>
      {calls.map((c) => {
        const isOpen = !!expanded[c.id] || c.status === "confirm";
        const icon =
          c.status === "running"
            ? "progress_activity"
            : c.status === "confirm"
              ? "gpp_maybe"
              : c.status === "done"
                ? "check_circle"
                : c.status === "denied"
                  ? "block"
                  : "error";
        const color =
          c.status === "error" || c.status === "denied"
            ? theme.colors.error
            : c.status === "confirm"
              ? theme.colors.activity.on
              : theme.colors.text.muted;
        const argsStr =
          c.arguments !== undefined && c.arguments !== null
            ? JSON.stringify(c.arguments, null, 2)
            : "";

        return (
          <div
            key={c.id}
            css={{
              border: `1px solid ${c.status === "confirm" ? theme.colors.activity.on : theme.colors.border}`,
              borderRadius: 8,
              background: theme.colors.background.light,
              padding: "6px 10px",
              display: "flex",
              flexDirection: "column",
              gap: 6,
            }}
          >
            <button
              type="button"
              onClick={() => setExpanded((prev) => ({ ...prev, [c.id]: !prev[c.id] }))}
              css={{
                border: "none",
                background: "transparent",
                padding: 0,
                cursor: "pointer",
                display: "flex",
                alignItems: "center",
                gap: 6,
                textAlign: "left",
                color: theme.colors.text.main,
                ...theme.typography.caption,
              }}
            >
              <span className="material-symbols-outlined" css={{ fontSize: 16, color }}>
                {icon}
              </span>
              <span css={{ fontFamily: theme.fonts.heading, fontWeight: 600 }}>
                {c.server_name}
              </span>
              <span css={{ color: theme.colors.text.muted }}>·</span>
              <span
                css={{
                  fontFamily: "ui-monospace, SFMono-Regular, Menlo, Monaco, monospace",
                }}
              >
                {c.tool}
              </span>
              <span
                css={{
                  marginLeft: "auto",
                  color: theme.colors.text.muted,
                  fontSize: 11,
                }}
              >
                {c.status === "running"
                  ? "running…"
                  : c.status === "confirm"
                    ? "awaiting approval"
                    : c.status === "denied"
                      ? "declined"
                      : c.status === "error"
                        ? "error"
                        : isOpen
                          ? "hide"
                          : "details"}
              </span>
            </button>
            {isOpen && (
              <div css={{ display: "flex", flexDirection: "column", gap: 6 }}>
                {argsStr && argsStr !== "{}" && (
                  <pre
                    css={{
                      margin: 0,
                      padding: "6px 8px",
                      borderRadius: 6,
                      background: theme.colors.background.main,
                      border: `1px solid ${theme.colors.border}`,
                      fontSize: 11,
                      overflowX: "auto",
                      maxHeight: 160,
                      color: theme.colors.text.muted,
                    }}
                  >
                    {argsStr}
                  </pre>
                )}
                {c.preview && (
                  <div
                    css={{
                      ...theme.typography.caption,
                      color: c.status === "error" ? theme.colors.error : theme.colors.text.muted,
                      whiteSpace: "pre-wrap",
                      wordBreak: "break-word",
                      maxHeight: 120,
                      overflowY: "auto",
                    }}
                  >
                    {c.preview}
                  </div>
                )}
              </div>
            )}
            {c.status === "confirm" && c.confirm_id && (
              <div
                css={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                  paddingTop: 2,
                }}
              >
                <span css={{ ...theme.typography.caption, color: theme.colors.text.muted }}>
                  {c.destructive
                    ? "destructive action — allow this tool to run?"
                    : "write action — allow this tool to run?"}
                </span>
                <div css={{ display: "flex", gap: 6 }}>
                  <button
                    type="button"
                    disabled={!!responding[c.confirm_id]}
                    onClick={() => void respond(c.confirm_id!, false)}
                    css={{
                      ...theme.typography.caption,
                      fontFamily: theme.fonts.heading,
                      padding: "4px 10px",
                      borderRadius: 6,
                      border: `1px solid ${theme.colors.border}`,
                      background: "transparent",
                      color: theme.colors.text.muted,
                      cursor: "pointer",
                    }}
                  >
                    deny
                  </button>
                  <button
                    type="button"
                    disabled={!!responding[c.confirm_id]}
                    onClick={() => void respond(c.confirm_id!, true)}
                    css={{
                      ...theme.typography.caption,
                      fontFamily: theme.fonts.heading,
                      padding: "4px 10px",
                      borderRadius: 6,
                      border: `1px solid ${c.destructive ? theme.colors.error : theme.colors.activity.on}`,
                      background: c.destructive ? theme.colors.error : theme.colors.activity.on,
                      color: "#fff",
                      cursor: "pointer",
                    }}
                  >
                    allow
                  </button>
                </div>
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
};

const UserMessageEditor = ({
  initial,
  onSave,
  onCancel,
}: {
  initial: string;
  onSave: (next: string) => void;
  onCancel: () => void;
}) => {
  const theme = useTheme();
  const [draft, setDraft] = useState(initial);
  const taRef = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    const el = taRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, window.innerHeight * 0.4)}px`;
    el.focus();
    // Place caret at the end so the user can keep typing without
    // clearing first.
    const end = el.value.length;
    el.setSelectionRange(end, end);
  }, []);
  const canSave = draft.trim().length > 0 && draft !== initial;
  return (
    <div
      css={{
        maxWidth: "78%",
        width: "100%",
        display: "flex",
        flexDirection: "column",
        gap: 6,
      }}
    >
      <textarea
        ref={taRef}
        value={draft}
        onChange={(e) => {
          setDraft(e.target.value);
          const el = e.currentTarget;
          el.style.height = "auto";
          el.style.height = `${Math.min(el.scrollHeight, window.innerHeight * 0.4)}px`;
        }}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            onCancel();
          } else if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
            e.preventDefault();
            if (canSave) onSave(draft.trim());
          }
        }}
        css={{
          ...theme.typography.body1,
          padding: "10px 14px",
          borderRadius: theme.border.radius,
          border: `1px solid ${theme.colors.activity.on}`,
          background: theme.colors.background.main,
          color: theme.colors.text.main,
          resize: "none",
          overflow: "auto",
          outline: "none",
          fontFamily: theme.fonts.body,
        }}
      />
      <div css={{ display: "flex", gap: 6, justifyContent: "flex-end" }}>
        <button
          type="button"
          onClick={onCancel}
          css={{
            ...theme.typography.caption,
            fontFamily: theme.fonts.heading,
            padding: "5px 10px",
            borderRadius: 4,
            border: `1px solid ${theme.colors.border}`,
            background: "transparent",
            color: theme.colors.text.muted,
            cursor: "pointer",
            "&:hover": { color: theme.colors.text.main },
          }}
        >
          cancel
        </button>
        <button
          type="button"
          disabled={!canSave}
          onClick={() => onSave(draft.trim())}
          css={{
            ...theme.typography.caption,
            fontFamily: theme.fonts.heading,
            padding: "5px 10px",
            borderRadius: 4,
            border: `1px solid ${theme.colors.activity.on}`,
            background: canSave ? theme.colors.activity.on : "transparent",
            color: canSave ? "#fff" : theme.colors.activity.on,
            cursor: "pointer",
            transition: "background 120ms ease, color 120ms ease",
            "&:disabled": { opacity: 0.5, cursor: "default" },
          }}
        >
          save and resend
        </button>
      </div>
    </div>
  );
};

/// Compact action row shown only on assistant rows whose generation
/// errored — lets the user retry (re-runs the prior user turn) or remove
/// the failed bubble. Hidden on still-pending rows; those use the stop
/// button on the composer.
const ErrorActions = ({
  msg,
  onRegenerate,
  onDeleteFrom,
  busy,
}: {
  msg: DisplayMessage;
  onRegenerate?: (id: number) => void;
  onDeleteFrom?: (id: number) => void;
  busy?: boolean;
}) => {
  const theme = useTheme();
  const canMutate = typeof msg.id === "number" && !busy;
  if (!canMutate) return null;
  return (
    <div
      css={{
        display: "flex",
        gap: 4,
        marginTop: 2,
      }}
    >
      {onRegenerate && (
        <ActionButton
          onClick={() => onRegenerate(msg.id!)}
          label="retry"
          icon="refresh"
          theme={theme}
        />
      )}
      {onDeleteFrom && (
        <ActionButton
          onClick={() => onDeleteFrom(msg.id!)}
          label="remove"
          icon="delete_outline"
          theme={theme}
        />
      )}
    </div>
  );
};

const MessageActions = ({
  msg,
  refs,
  onDeleteFrom,
  onRegenerate,
  onRegenerateFromUser,
  onRemix,
  onInpaint,
  onEdit,
  ttsAvailable,
  priorUserContent,
  busy,
}: {
  msg: DisplayMessage;
  refs: ImageRef[];
  onDeleteFrom?: (id: number) => void;
  onRegenerate?: (id: number) => void;
  onRegenerateFromUser?: (id: number) => void;
  onRemix?: (src: string) => void;
  onInpaint?: (src: string) => void;
  onEdit?: () => void;
  ttsAvailable?: boolean;
  priorUserContent?: string;
  busy?: boolean;
}) => {
  const theme = useTheme();
  const [flash, setFlash] = useState(false);
  const [ttsState, setTtsState] = useState<"idle" | "loading" | "playing">("idle");
  const audioRef = useRef<HTMLAudioElement | null>(null);
  const isAssistant = msg.role === "assistant";
  // Pull the live list of loaded voices so we send a slug that actually
  // exists upstream — piper rejects unknown voices with a 4xx. SWR keeps
  // this cached across messages.
  const { data: voicesData } = useSWR(ttsAvailable ? "/api/voices" : null, api.voices);

  useEffect(() => {
    return () => {
      audioRef.current?.pause();
      const url = audioRef.current?.src;
      audioRef.current = null;
      if (url?.startsWith("blob:")) URL.revokeObjectURL(url);
    };
  }, []);

  const cleanupAudio = () => {
    const audio = audioRef.current;
    if (!audio) return;
    try {
      audio.pause();
    } catch {
      // ignore
    }
    const url = audio.src;
    audioRef.current = null;
    if (url?.startsWith("blob:")) URL.revokeObjectURL(url);
  };

  const toggleTts = async () => {
    if (ttsState === "playing") {
      // Drive the stop path directly instead of waiting for audio.onpause
      // to bounce back through state — Safari fires pause without
      // setting `ended=true` on short clips, which was incorrectly
      // flipping state to idle mid-playback.
      cleanupAudio();
      setTtsState("idle");
      return;
    }
    if (ttsState === "loading") return;
    if (!msg.content) return;
    setTtsState("loading");
    try {
      const voices = normalizeVoices(voicesData);
      const voice = pickVoice(msg.content, priorUserContent, voices, readVoiceOverride());
      // Strip markdown so piper doesn't announce "asterisk asterisk"
      // around every emphasized word or read code-fence backticks.
      const spoken = markdownToSpeech(msg.content);
      if (!spoken) {
        setTtsState("idle");
        return;
      }
      const res = await fetch("/api/tts", {
        method: "POST",
        credentials: "include",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ text: spoken, voice }),
      });
      if (!res.ok) throw new Error(`${res.status}`);
      const contentType = res.headers.get("content-type")?.split(";")[0].trim() ?? "audio/wav";
      const mseMime = mseMimeFor(contentType);

      // MSE path: stream-decode while the body is still arriving. Only
      // engages for codecs the browser actually supports (typically
      // webm/opus from the transcoded piper output). WAV stays on the
      // blob fallback since most browsers reject `audio/wav` in MSE.
      if (mseMime && res.body && typeof MediaSource !== "undefined") {
        const audio = new Audio();
        const ms = new MediaSource();
        const objectUrl = URL.createObjectURL(ms);
        audio.src = objectUrl;
        audioRef.current = audio;
        // Natural-end / error paths set idle. We intentionally don't
        // listen for `pause` here — iOS Safari fires pause without
        // setting `ended=true` on short clips, which would otherwise
        // bounce state to idle mid-playback.
        audio.onended = () => {
          URL.revokeObjectURL(objectUrl);
          audioRef.current = null;
          setTtsState("idle");
        };
        audio.onerror = () => {
          URL.revokeObjectURL(objectUrl);
          audioRef.current = null;
          setTtsState("idle");
        };
        ms.addEventListener("sourceopen", () => {
          let sb: SourceBuffer;
          try {
            sb = ms.addSourceBuffer(mseMime);
          } catch (err) {
            console.error("mse addSourceBuffer failed", err);
            audio.pause();
            return;
          }
          const reader = res.body!.getReader();
          const append = (chunk: ArrayBuffer) =>
            new Promise<void>((resolve) => {
              sb.addEventListener("updateend", () => resolve(), {
                once: true,
              });
              sb.appendBuffer(chunk);
            });
          (async () => {
            try {
              while (true) {
                const { value, done } = await reader.read();
                if (done) break;
                if (value && value.byteLength > 0) {
                  // Copy into a fresh ArrayBuffer — the Web Streams
                  // reader can hand back views whose underlying buffer
                  // is shared, and SourceBuffer.appendBuffer rejects
                  // SharedArrayBuffer-backed views.
                  const copy = new Uint8Array(value.byteLength);
                  copy.set(value);
                  await append(copy.buffer);
                }
              }
              if (sb.updating) {
                sb.addEventListener(
                  "updateend",
                  () => {
                    if (ms.readyState === "open") ms.endOfStream();
                  },
                  { once: true },
                );
              } else if (ms.readyState === "open") {
                ms.endOfStream();
              }
            } catch (err) {
              console.error("mse stream pump failed", err);
              if (ms.readyState === "open") {
                try {
                  ms.endOfStream("decode");
                } catch {
                  // ignore
                }
              }
            }
          })();
        });
        setTtsState("playing");
        await audio.play();
        return;
      }

      // Fallback: buffer the body to a Blob and let <audio> play it.
      // Used for raw WAV (MSE rejects it on most browsers) and when
      // MediaSource is unavailable.
      const blob = await res.blob();
      const url = URL.createObjectURL(blob);
      const audio = new Audio(url);
      audioRef.current = audio;
      // Same iOS gotcha as the MSE branch — onpause fires before
      // onended on Safari so we only flip on the explicit end / error
      // events. Manual stop happens through `cleanupAudio` instead.
      audio.onended = () => {
        URL.revokeObjectURL(url);
        audioRef.current = null;
        setTtsState("idle");
      };
      audio.onerror = () => {
        URL.revokeObjectURL(url);
        audioRef.current = null;
        setTtsState("idle");
      };
      setTtsState("playing");
      await audio.play();
    } catch (e) {
      console.error("tts failed", e);
      setTtsState("idle");
    }
  };

  /// Map upstream Content-Type onto a MediaSource codec string the
  /// browser will accept. Returns null for formats MSE doesn't support
  /// (notably raw WAV in Safari / Firefox) so the caller can pick a
  /// safe blob fallback.
  // (Hoisted via function declaration so it can sit below the JSX block.)
  function mseMimeFor(contentType: string): string | null {
    if (typeof MediaSource === "undefined") return null;
    const lower = contentType.toLowerCase();
    const candidates: string[] = [];
    if (lower.startsWith("audio/webm")) {
      candidates.push('audio/webm; codecs="opus"', "audio/webm");
    } else if (lower.startsWith("audio/ogg")) {
      candidates.push('audio/ogg; codecs="opus"', "audio/ogg");
    } else if (lower.startsWith("audio/mp4")) {
      candidates.push('audio/mp4; codecs="mp4a.40.2"', "audio/mp4");
    } else if (lower.startsWith("audio/mpeg")) {
      candidates.push("audio/mpeg");
    }
    return candidates.find((c) => MediaSource.isTypeSupported(c)) ?? null;
  }
  // Image-side actions only apply to assistant messages — user uploads
  // came from the user's own device, no point copying or re-downloading.
  const firstImage = isAssistant ? refs[0] : undefined;
  const canMutate = typeof msg.id === "number" && !busy;

  const copy = async () => {
    try {
      if (firstImage) {
        const raw = await (await fetch(firstImage.src)).blob();
        const blob = new Blob([raw], { type: "image/png" });
        await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
      } else if (msg.content) {
        await navigator.clipboard.writeText(msg.content);
      } else {
        return;
      }
      setFlash(true);
      window.setTimeout(() => setFlash(false), 1200);
    } catch (e) {
      console.error("copy failed", e);
    }
  };

  const downloadImage = () => {
    if (!firstImage) return;
    const a = document.createElement("a");
    a.href = firstImage.src;
    a.download = `chat-image-${Date.now()}.png`;
    document.body.appendChild(a);
    a.click();
    a.remove();
  };

  // Force the action row visible while TTS is in flight. The wrapping
  // bubble fades these on pointer-leave; without the override, mid-
  // playback the stop button would vanish along with everything else
  // and leave the user no way to halt the audio without clicking back
  // onto the bubble.
  const ttsActive = ttsState !== "idle";
  return (
    <div
      className="message-actions"
      style={ttsActive ? { opacity: 1 } : undefined}
      css={{
        display: "flex",
        alignItems: "center",
        gap: 4,
        marginTop: 2,
      }}
    >
      <ActionButton
        onClick={copy}
        label={flash ? "copied" : firstImage ? "copy image" : "copy text"}
        icon={flash ? "check" : "content_copy"}
        theme={theme}
      />
      {firstImage && (
        <ActionButton
          onClick={downloadImage}
          label="download image"
          icon="download"
          theme={theme}
        />
      )}
      {firstImage && onRemix && (
        <ActionButton
          onClick={() => onRemix(firstImage.src)}
          label="remix as new prompt"
          icon="auto_awesome"
          theme={theme}
        />
      )}
      {firstImage && onInpaint && (
        <ActionButton
          onClick={() => onInpaint(firstImage.src)}
          label="inpaint a region"
          icon="brush"
          theme={theme}
        />
      )}
      {isAssistant && ttsAvailable && msg.content && (
        <ActionButton
          onClick={() => void toggleTts()}
          label={
            ttsState === "playing"
              ? "stop reading"
              : ttsState === "loading"
                ? "loading audio"
                : "read aloud"
          }
          icon={
            ttsState === "playing"
              ? "stop_circle"
              : ttsState === "loading"
                ? "graphic_eq"
                : "volume_up"
          }
          theme={theme}
        />
      )}
      {onEdit && canMutate && msg.role === "user" && (
        <ActionButton onClick={() => onEdit()} label="edit and resend" icon="edit" theme={theme} />
      )}
      {onRegenerateFromUser && canMutate && msg.role === "user" && (
        <ActionButton
          onClick={() => onRegenerateFromUser(msg.id!)}
          label="regenerate reply"
          icon="refresh"
          theme={theme}
        />
      )}
      {onRegenerate && canMutate && msg.role === "assistant" && (
        <ActionButton
          onClick={() => onRegenerate(msg.id!)}
          label="regenerate"
          icon="refresh"
          theme={theme}
        />
      )}
      {onDeleteFrom && canMutate && (
        <ActionButton
          onClick={() => onDeleteFrom(msg.id!)}
          label="delete from here"
          icon="delete_outline"
          theme={theme}
        />
      )}
      {msg.stats && <StatsCaption stats={msg.stats} />}
    </div>
  );
};

type ActionButtonProps = {
  onClick: () => void | Promise<void>;
  label: string;
  icon: string;
  theme: Theme;
};

const ActionButton = ({ onClick, label, icon, theme }: ActionButtonProps) => (
  <button
    type="button"
    aria-label={label}
    title={label}
    onClick={() => void onClick()}
    css={{
      width: 28,
      height: 28,
      display: "flex",
      alignItems: "center",
      justifyContent: "center",
      border: "none",
      borderRadius: 6,
      background: "transparent",
      color: theme.colors.text.muted,
      cursor: "pointer",
      "&:hover": {
        background: theme.colors.background.light,
        color: theme.colors.text.main,
      },
    }}
  >
    <span className="material-symbols-outlined" css={{ fontSize: 18 }}>
      {icon}
    </span>
  </button>
);

const CollapsibleCaption = ({ text }: { text: string }) => {
  const theme = useTheme();
  const [open, setOpen] = useState(false);
  return (
    <details
      open={open}
      onToggle={(e) => setOpen((e.currentTarget as HTMLDetailsElement).open)}
      css={{
        maxWidth: 480,
        ...theme.typography.caption,
        color: theme.colors.text.muted,
      }}
    >
      <summary
        css={{
          cursor: "pointer",
          display: "inline-flex",
          alignItems: "center",
          gap: 4,
          color: theme.colors.text.muted,
          listStyle: "none",
          "&::-webkit-details-marker": { display: "none" },
          "&:hover": { color: theme.colors.text.main },
        }}
      >
        <span
          className="material-symbols-outlined"
          css={{
            fontSize: 16,
            transition: "transform 120ms ease",
            transform: open ? "rotate(90deg)" : "rotate(0deg)",
          }}
        >
          chevron_right
        </span>
        {open ? "hide prompt" : "show prompt"}
      </summary>
      <div css={{ marginTop: 4, fontStyle: "italic" }}>{text}</div>
    </details>
  );
};

const SourcesChip = ({ sources, theme }: { sources: Source[]; theme: Theme }) => {
  const pillCss = {
    padding: "1px 6px",
    borderRadius: 4,
    background: theme.colors.background.light,
    border: `1px solid ${theme.colors.border}`,
    color: theme.colors.text.muted,
    fontFamily: "ui-monospace, SFMono-Regular, Menlo, Monaco, monospace",
    fontSize: 11,
  } as const;
  // A mixed turn (uploaded documents plus live results) gets the web
  // glyph — it's the more surprising half of the provenance.
  const anyWeb = sources.some((s) => s.kind === "web");
  return (
    <div
      css={{
        display: "flex",
        flexWrap: "wrap",
        alignItems: "center",
        gap: 4,
        ...theme.typography.caption,
        color: theme.colors.text.muted,
      }}
    >
      <span className="material-symbols-outlined" aria-hidden css={{ fontSize: 14 }}>
        {anyWeb ? "travel_explore" : "menu_book"}
      </span>
      <span>from</span>
      {sources.map((s) =>
        s.url ? (
          <a
            key={s.url}
            href={s.url}
            target="_blank"
            rel="noopener noreferrer"
            title={s.url}
            css={{
              ...pillCss,
              color: theme.colors.activity.on,
              textDecoration: "none",
              "&:hover": { textDecoration: "underline" },
            }}
          >
            {s.name}
          </a>
        ) : (
          <span
            key={s.name}
            title={
              typeof s.score === "number" ? `relevance ${(s.score * 100).toFixed(0)}%` : undefined
            }
            css={pillCss}
          >
            {s.name}
          </span>
        ),
      )}
    </div>
  );
};

const StatsCaption = ({
  stats,
}: {
  stats: { tokens: number; prompt_tokens: number; tokens_per_sec: number };
}) => {
  const theme = useTheme();
  const tps =
    stats.tokens_per_sec >= 10 ? stats.tokens_per_sec.toFixed(0) : stats.tokens_per_sec.toFixed(1);
  return (
    <span
      css={{
        ...theme.typography.caption,
        color: theme.colors.text.muted,
        fontFamily: "ui-monospace, SFMono-Regular, Menlo, Monaco, monospace",
        fontSize: 11,
        marginLeft: "auto",
      }}
      title={`${stats.prompt_tokens} prompt + ${stats.tokens} output tokens`}
    >
      {stats.tokens} tok · {tps} t/s
    </span>
  );
};

const ImageGenPlaceholder = ({
  progress,
  previewDataUrl,
  queued,
  queuedAhead,
}: {
  progress?: { value: number; max: number };
  previewDataUrl?: string;
  queued?: boolean;
  queuedAhead?: number;
}) => {
  const theme = useTheme();
  const queuedLabel =
    queuedAhead && queuedAhead > 0
      ? `queued — ${queuedAhead} ${queuedAhead === 1 ? "job" : "jobs"} ahead…`
      : "queued — waiting for gpu…";
  const stepLabel = queued
    ? queuedLabel
    : progress && progress.max > 0
      ? `step ${progress.value} / ${progress.max}`
      : "rendering image…";
  const pct =
    progress && progress.max > 0
      ? Math.min(100, Math.round((progress.value / progress.max) * 100))
      : null;
  return (
    <div
      css={{
        position: "relative",
        width: "min(480px, 100%)",
        aspectRatio: "1 / 1",
        borderRadius: theme.border.radius,
        border: `1px dashed ${theme.colors.border}`,
        background: theme.colors.background.light,
        overflow: "hidden",
        display: "flex",
        flexDirection: "column",
        alignItems: "center",
        justifyContent: "center",
        gap: 10,
        color: theme.colors.text.muted,
      }}
    >
      {previewDataUrl ? (
        <img
          src={previewDataUrl}
          alt=""
          css={{
            position: "absolute",
            inset: 0,
            width: "100%",
            height: "100%",
            objectFit: "contain",
            // Soften the early latent-decode previews — they're blocky
            // and saturated by nature.
            filter: "saturate(0.85)",
          }}
        />
      ) : (
        <span
          className="material-symbols-outlined"
          css={{
            fontSize: 36,
            animation: "chat-pulse 1.6s ease-in-out infinite",
            "@keyframes chat-pulse": {
              "0%, 100%": { opacity: 0.35 },
              "50%": { opacity: 1 },
            },
          }}
        >
          image
        </span>
      )}
      <div
        css={{
          position: "absolute",
          left: 0,
          right: 0,
          bottom: 0,
          padding: "10px 12px 12px",
          background: previewDataUrl
            ? "linear-gradient(180deg, rgba(0,0,0,0) 0%, rgba(0,0,0,0.55) 100%)"
            : "transparent",
          color: previewDataUrl ? "#fff" : theme.colors.text.muted,
          display: "flex",
          flexDirection: "column",
          gap: 6,
        }}
      >
        {pct !== null && (
          <div
            aria-hidden
            css={{
              height: 3,
              borderRadius: 2,
              background: previewDataUrl ? "rgba(255,255,255,0.25)" : theme.colors.background.main,
              overflow: "hidden",
            }}
          >
            <div
              css={{
                height: "100%",
                width: `${pct}%`,
                background: theme.colors.activity.on,
                transition: "width 240ms ease",
              }}
            />
          </div>
        )}
        <div
          css={{
            ...theme.typography.caption,
            textAlign: "center",
            textShadow: previewDataUrl ? "0 1px 2px rgba(0,0,0,0.4)" : "none",
          }}
        >
          {stepLabel}
        </div>
      </div>
    </div>
  );
};

export default MessageView;
