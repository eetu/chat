import { type Theme, useTheme } from "@emotion/react";
import { createFileRoute, useNavigate } from "@tanstack/react-router";
import { ArrowLeft, X } from "lucide-react";
import { useMemo, useRef, useState } from "react";
import useSWR from "swr";

import {
  api,
  type Document,
  type McpAuthType,
  type McpServer,
  type McpTestResult,
  type Me,
  type Status,
} from "../api";
import { askConfirm } from "../confirm";
import { mq } from "../mq";
import { type ThemeOverride, useThemeOverride } from "../theme";
import {
  normalizeVoices,
  readSttLangPref,
  readVoiceOverride,
  type SttLangPref,
  SUPPORTED_STT_LANGS,
  writeSttLangPref,
  writeVoiceOverride,
} from "../tts";

const RAG_MODEL_KEY = "chat:ragModel";

const SettingsView = () => {
  const theme = useTheme();
  const navigate = useNavigate();
  const { data: me } = useSWR<Me>("/api/me", api.me);
  const { data: status } = useSWR<Status>("/status", api.status);
  const ttsAvailable = status?.voice_out_available ?? false;
  const sttAvailable = status?.voice_in_available ?? false;
  const ragAvailable = status?.rag_available ?? false;

  return (
    <div
      css={{
        flex: 1,
        overflowY: "auto",
        padding: "60px 24px 32px",
        [mq[0]]: { padding: "60px 16px 24px" },
      }}
    >
      <div
        css={{
          maxWidth: 720,
          margin: "0 auto",
          display: "flex",
          flexDirection: "column",
          gap: 28,
        }}
      >
        <div
          css={{
            display: "flex",
            alignItems: "center",
            gap: 8,
          }}
        >
          <button
            type="button"
            aria-label="back"
            onClick={() => navigate({ to: "/" })}
            css={{
              width: 28,
              height: 28,
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              border: "none",
              borderRadius: 4,
              background: "transparent",
              color: theme.colors.text.muted,
              cursor: "pointer",
              "&:hover": {
                background: theme.colors.background.main,
                color: theme.colors.text.main,
              },
            }}
          >
            <ArrowLeft size={20} />
          </button>
          <h1
            css={{
              ...theme.typography.h2,
              color: theme.colors.text.main,
              margin: 0,
            }}
          >
            settings
          </h1>
        </div>

        {me && <AccountSection me={me} theme={theme} />}
        <AppearanceSection theme={theme} />
        <McpSection theme={theme} />
        {(ttsAvailable || sttAvailable) && (
          <VoiceSection theme={theme} ttsAvailable={ttsAvailable} sttAvailable={sttAvailable} />
        )}
        {ragAvailable && <DocumentsSection theme={theme} />}
      </div>
    </div>
  );
};

const McpSection = ({ theme }: { theme: Theme }) => {
  const { data, mutate } = useSWR<{ servers: McpServer[] }>("/api/mcp/servers", api.listMcpServers);
  const servers = data?.servers ?? [];
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [authType, setAuthType] = useState<McpAuthType>("none");
  const [bearerToken, setBearerToken] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(() => {
    try {
      const q = new URLSearchParams(window.location.search);
      return q.get("mcp_error");
    } catch {
      return null;
    }
  });
  const [connectedBanner] = useState<string | null>(() => {
    try {
      const q = new URLSearchParams(window.location.search);
      return q.get("mcp_connected");
    } catch {
      return null;
    }
  });
  const [testResults, setTestResults] = useState<Record<string, McpTestResult>>({});
  const [testingId, setTestingId] = useState<string | null>(null);

  const onAdd = async () => {
    if (!name.trim() || !url.trim()) return;
    setBusy(true);
    setError(null);
    try {
      await api.createMcpServer({
        name: name.trim(),
        url: url.trim(),
        auth_type: authType,
        bearer_token: authType === "bearer" ? bearerToken.trim() || undefined : undefined,
      });
      setName("");
      setUrl("");
      setAuthType("none");
      setBearerToken("");
      await mutate();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const onTest = async (id: string) => {
    setTestingId(id);
    try {
      const res = await api.testMcpServer(id);
      setTestResults((prev) => ({ ...prev, [id]: res }));
    } catch (e) {
      setTestResults((prev) => ({
        ...prev,
        [id]: { ok: false, error: String(e) },
      }));
    } finally {
      setTestingId(null);
    }
  };

  const onDisconnect = async (id: string) => {
    try {
      await api.disconnectMcpServer(id);
      await mutate();
    } catch (e) {
      setError(String(e));
    }
  };

  const onDelete = async (id: string) => {
    const ok = await askConfirm({
      title: "remove this mcp server?",
      confirmLabel: "remove",
      destructive: true,
    });
    if (!ok) return;
    try {
      await api.deleteMcpServer(id);
      await mutate();
    } catch (e) {
      setError(String(e));
    }
  };

  const inputCss = {
    ...theme.typography.body2,
    padding: "6px 10px",
    borderRadius: 4,
    border: `1px solid ${theme.colors.border}`,
    background: theme.colors.background.main,
    color: theme.colors.text.main,
    outline: "none",
  };

  return (
    <section css={{ display: "flex", flexDirection: "column", gap: 14 }}>
      <h2
        css={{
          ...theme.typography.h3,
          color: theme.colors.text.main,
          margin: 0,
        }}
      >
        mcp servers
      </h2>
      <p
        css={{
          ...theme.typography.body2,
          color: theme.colors.text.muted,
          margin: 0,
          lineHeight: 1.5,
        }}
      >
        connect external tool servers over streamable HTTP MCP (such as your knowledge base).
        org-configured servers appear for everyone with per-user OAuth sign-in; custom servers are
        private to your account. read-only tools run automatically; write actions ask for your
        approval inline.
      </p>
      {connectedBanner && (
        <div
          css={{
            ...theme.typography.caption,
            color: theme.colors.activity.on,
            padding: "8px 12px",
            borderRadius: 6,
            border: `1px solid ${theme.colors.activity.on}`,
            background: theme.colors.background.light,
          }}
        >
          connected to {connectedBanner} — toggle it from the composer toolbar to use its tools.
        </div>
      )}
      {error && (
        <div
          css={{
            ...theme.typography.caption,
            color: theme.colors.error,
          }}
        >
          {error}
        </div>
      )}
      {servers.length > 0 && (
        <div css={{ display: "flex", flexDirection: "column", gap: 8 }}>
          {servers.map((s) => {
            const test = testResults[s.id];
            return (
              <div
                key={s.id}
                css={{
                  padding: "10px 12px",
                  borderRadius: 6,
                  border: `1px solid ${theme.colors.border}`,
                  background: theme.colors.background.light,
                  display: "flex",
                  flexDirection: "column",
                  gap: 6,
                }}
              >
                <div
                  css={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 8,
                    flexWrap: "wrap",
                  }}
                >
                  <div css={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                    <span
                      css={{
                        ...theme.typography.body2,
                        fontWeight: 600,
                        color: theme.colors.text.main,
                      }}
                    >
                      {s.name}
                    </span>
                    <span
                      css={{
                        ...theme.typography.caption,
                        padding: "1px 6px",
                        borderRadius: 4,
                        border: `1px solid ${theme.colors.border}`,
                        color: theme.colors.text.muted,
                      }}
                    >
                      {s.scope}
                    </span>
                    <span
                      css={{
                        ...theme.typography.caption,
                        color: s.connected ? theme.colors.activity.on : theme.colors.text.muted,
                      }}
                    >
                      {s.auth_type === "oauth"
                        ? s.connected
                          ? "connected"
                          : "sign in required"
                        : s.auth_type}
                    </span>
                  </div>
                  <div css={{ display: "flex", alignItems: "center", gap: 6 }}>
                    {s.auth_type === "oauth" && !s.connected && (
                      <a
                        href={`/api/mcp/servers/${encodeURIComponent(s.id)}/oauth/start?return_to=%2Fsettings`}
                        css={{
                          ...neutralButton(theme),
                          textDecoration: "none",
                          borderColor: theme.colors.activity.on,
                          color: theme.colors.activity.on,
                        }}
                      >
                        connect
                      </a>
                    )}
                    {s.auth_type === "oauth" && s.connected && (
                      <button
                        type="button"
                        onClick={() => void onDisconnect(s.id)}
                        css={neutralButton(theme)}
                      >
                        disconnect
                      </button>
                    )}
                    <button
                      type="button"
                      disabled={testingId === s.id}
                      onClick={() => void onTest(s.id)}
                      css={neutralButton(theme)}
                    >
                      {testingId === s.id ? "testing…" : "test"}
                    </button>
                    {s.scope === "user" && (
                      <button
                        type="button"
                        onClick={() => void onDelete(s.id)}
                        css={dangerButton(theme, false)}
                      >
                        remove
                      </button>
                    )}
                  </div>
                </div>
                <div
                  css={{
                    ...theme.typography.caption,
                    color: theme.colors.text.muted,
                    fontFamily: "ui-monospace, SFMono-Regular, Menlo, Monaco, monospace",
                    wordBreak: "break-all",
                  }}
                >
                  {s.url}
                </div>
                {test && (
                  <div
                    css={{
                      ...theme.typography.caption,
                      color: test.ok ? theme.colors.activity.on : theme.colors.error,
                    }}
                  >
                    {test.ok
                      ? `connected${test.server_name ? ` (${test.server_name})` : ""} · ${test.tool_count ?? 0} tool${test.tool_count === 1 ? "" : "s"} available`
                      : (test.error ?? "connection failed")}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
      <div
        css={{
          padding: 12,
          borderRadius: 6,
          border: `1px solid ${theme.colors.border}`,
          background: theme.colors.background.light,
          display: "flex",
          flexDirection: "column",
          gap: 10,
        }}
      >
        <span
          css={{
            ...theme.typography.caption,
            fontFamily: theme.fonts.heading,
            color: theme.colors.text.muted,
          }}
        >
          add custom mcp server
        </span>
        <div
          css={{
            display: "grid",
            gridTemplateColumns: "1fr 2fr",
            gap: 8,
            [mq[0]]: { gridTemplateColumns: "1fr" },
          }}
        >
          <input
            type="text"
            placeholder="name (e.g. my kb)"
            value={name}
            onChange={(e) => setName(e.target.value)}
            css={inputCss}
          />
          <input
            type="url"
            placeholder="https://server.example/mcp"
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            css={inputCss}
          />
        </div>
        <div css={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
          <select
            aria-label="authentication mode"
            value={authType}
            onChange={(e) => setAuthType(e.target.value as McpAuthType)}
            css={inputCss}
          >
            <option value="none">no auth</option>
            <option value="bearer">bearer token</option>
            <option value="oauth">oauth (sso)</option>
          </select>
          {authType === "bearer" && (
            <input
              type="password"
              placeholder="bearer token"
              value={bearerToken}
              onChange={(e) => setBearerToken(e.target.value)}
              css={{ ...inputCss, flex: 1, minWidth: 160 }}
            />
          )}
          <button
            type="button"
            disabled={busy || !name.trim() || !url.trim()}
            onClick={() => void onAdd()}
            css={{
              ...neutralButton(theme),
              marginLeft: "auto",
              borderColor: theme.colors.activity.on,
              color: theme.colors.activity.on,
            }}
          >
            {busy ? "adding…" : "add server"}
          </button>
        </div>
      </div>
    </section>
  );
};

const DocumentsSection = ({ theme }: { theme: Theme }) => {
  const { data: docs, mutate } = useSWR<Document[]>("/api/documents", api.listDocuments);
  const { data: modelsData } = useSWR("/api/embedding-models", () => api.embeddingModels());
  const models = modelsData?.models ?? [];
  const fileRef = useRef<HTMLInputElement>(null);
  const [model, setModel] = useState<string>(() => {
    try {
      return window.localStorage.getItem(RAG_MODEL_KEY) ?? "";
    } catch {
      return "";
    }
  });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Default to the first detected model when nothing is stored yet.
  if (!model && models.length > 0) {
    setModel(models[0]);
    try {
      window.localStorage.setItem(RAG_MODEL_KEY, models[0]);
    } catch {
      // ignore
    }
  }

  const onModelChange = (next: string) => {
    setModel(next);
    try {
      window.localStorage.setItem(RAG_MODEL_KEY, next);
    } catch {
      // ignore
    }
  };

  const onPickFile = async (file: File) => {
    setBusy(true);
    setError(null);
    try {
      const dataUrl = await new Promise<string>((resolve, reject) => {
        const r = new FileReader();
        r.onload = () => resolve(String(r.result));
        r.onerror = () => reject(r.error);
        r.readAsDataURL(file);
      });
      const comma = dataUrl.indexOf(",");
      const b64 = comma >= 0 ? dataUrl.slice(comma + 1) : "";
      if (!b64) throw new Error("could not read file");
      await api.uploadDocument({
        name: file.name,
        content_b64: b64,
        mime: file.type || undefined,
        model: model || undefined,
      });
      await mutate();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
      if (fileRef.current) fileRef.current.value = "";
    }
  };

  const onDelete = async (id: number) => {
    const ok = await askConfirm({
      title: "delete this document?",
      body: "chats stop drawing on it. upload it again to bring it back.",
      confirmLabel: "delete",
      destructive: true,
    });
    if (!ok) return;
    try {
      await api.deleteDocument(id);
      await mutate();
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <section css={{ display: "flex", flexDirection: "column", gap: 14 }}>
      <h2
        css={{
          ...theme.typography.h3,
          color: theme.colors.text.main,
          margin: 0,
        }}
      >
        documents
      </h2>
      <p
        css={{
          ...theme.typography.body2,
          color: theme.colors.text.muted,
          margin: 0,
          lineHeight: 1.5,
        }}
      >
        give the assistant your own notes to consult while answering. upload a text, markdown, or
        pdf file (manuals work great) and each chat turn quietly looks up the few most relevant
        passages and feeds them in as background. nothing leaves the box — files live in this
        user&apos;s sqlite store and are never shared with other accounts.
      </p>
      <Row
        label="embedding model"
        detail={
          <span
            css={{
              ...theme.typography.body2,
              color: theme.colors.text.muted,
            }}
          >
            the model that turns text into vectors. picks from whatever ollama has installed locally
            with the &quot;embedding&quot; capability. switch any time — already-uploaded documents
            keep their original vectors until you delete and re-upload them.
          </span>
        }
        theme={theme}
      >
        <select
          value={model}
          onChange={(e) => onModelChange(e.target.value)}
          disabled={models.length === 0}
          css={{
            ...theme.typography.body2,
            padding: "5px 8px",
            borderRadius: 4,
            border: `1px solid ${theme.colors.border}`,
            background: theme.colors.background.main,
            color: theme.colors.text.main,
            cursor: models.length === 0 ? "default" : "pointer",
            outline: "none",
          }}
        >
          {models.length === 0 && <option value="">none detected</option>}
          {models.map((m) => (
            <option key={m} value={m}>
              {m}
            </option>
          ))}
        </select>
      </Row>
      <Row
        label="upload"
        detail={
          <span
            css={{
              ...theme.typography.body2,
              color: theme.colors.text.muted,
            }}
          >
            plain text, markdown, or pdf. pdf text is extracted server-side (no ocr — image-only
            pdfs come up empty). text is split into overlapping ~800-character windows and embedded
            once on upload so chat stays fast.
          </span>
        }
        theme={theme}
      >
        <input
          ref={fileRef}
          type="file"
          accept=".txt,.md,.markdown,.pdf,text/plain,text/markdown,application/pdf"
          disabled={busy || !model}
          onChange={(e) => {
            const f = e.target.files?.[0];
            if (f) void onPickFile(f);
          }}
          css={{ display: "none" }}
        />
        <button
          type="button"
          onClick={() => fileRef.current?.click()}
          disabled={busy || !model}
          css={{
            ...theme.typography.body2,
            fontFamily: theme.fonts.heading,
            padding: "6px 12px",
            borderRadius: 4,
            border: `1px solid ${theme.colors.border}`,
            background: "transparent",
            color: theme.colors.text.main,
            cursor: "pointer",
            "&:hover": { background: theme.colors.background.main },
            "&:disabled": { opacity: 0.5, cursor: "default" },
          }}
        >
          {busy ? "ingesting…" : "pick file"}
        </button>
      </Row>
      {error && (
        <div
          css={{
            ...theme.typography.caption,
            color: theme.colors.error,
          }}
        >
          {error}
        </div>
      )}
      <div css={{ display: "flex", flexDirection: "column", gap: 6 }}>
        {(docs ?? []).map((d) => (
          <div
            key={d.id}
            css={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              padding: "8px 10px",
              borderRadius: 4,
              border: `1px solid ${theme.colors.border}`,
              gap: 12,
            }}
          >
            <div
              css={{
                display: "flex",
                flexDirection: "column",
                gap: 2,
                flex: 1,
                minWidth: 0,
              }}
            >
              <span
                css={{
                  ...theme.typography.body2,
                  color: theme.colors.text.main,
                  whiteSpace: "nowrap",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                }}
                title={d.name}
              >
                {d.name}
              </span>
              <span
                css={{
                  ...theme.typography.caption,
                  color: theme.colors.text.muted,
                }}
              >
                {d.chunk_count} chunk{d.chunk_count === 1 ? "" : "s"} ·{" "}
                {Math.max(1, Math.round(d.size_bytes / 1024))} kb
              </span>
            </div>
            <button
              type="button"
              aria-label="delete document"
              onClick={() => void onDelete(d.id)}
              css={{
                width: 28,
                height: 28,
                display: "flex",
                alignItems: "center",
                justifyContent: "center",
                border: "none",
                borderRadius: 4,
                background: "transparent",
                color: theme.colors.text.muted,
                cursor: "pointer",
                "&:hover": {
                  background: theme.colors.background.main,
                  color: theme.colors.error,
                },
              }}
            >
              <X size={18} />
            </button>
          </div>
        ))}
        {docs && docs.length === 0 && (
          <div
            css={{
              ...theme.typography.caption,
              color: theme.colors.text.muted,
            }}
          >
            no documents yet
          </div>
        )}
      </div>
    </section>
  );
};

const AppearanceSection = ({ theme }: { theme: Theme }) => {
  const { override, setOverride } = useThemeOverride();
  return (
    <section css={{ display: "flex", flexDirection: "column", gap: 14 }}>
      <h2
        css={{
          ...theme.typography.h3,
          color: theme.colors.text.main,
          margin: 0,
        }}
      >
        appearance
      </h2>
      <Row
        label="theme"
        detail={
          <span
            css={{
              ...theme.typography.body2,
              color: theme.colors.text.muted,
            }}
          >
            system follows the os preference; light / dark force the look regardless of
            prefers-color-scheme.
          </span>
        }
        theme={theme}
      >
        <select
          value={override}
          onChange={(e) => setOverride(e.target.value as ThemeOverride)}
          css={{
            ...theme.typography.body2,
            padding: "5px 8px",
            borderRadius: 4,
            border: `1px solid ${theme.colors.border}`,
            background: theme.colors.background.main,
            color: theme.colors.text.main,
            cursor: "pointer",
            outline: "none",
          }}
        >
          <option value="system">system</option>
          <option value="light">light</option>
          <option value="dark">dark</option>
        </select>
      </Row>
    </section>
  );
};

const VoiceSection = ({
  theme,
  ttsAvailable,
  sttAvailable,
}: {
  theme: Theme;
  ttsAvailable: boolean;
  sttAvailable: boolean;
}) => {
  const { data: voicesData } = useSWR(ttsAvailable ? "/api/voices" : null, api.voices);
  const voices = useMemo(() => normalizeVoices(voicesData), [voicesData]);
  const [ttsOverride, setTtsOverride] = useState<string>(() => readVoiceOverride() ?? "auto");
  const onTtsChange = (e: React.ChangeEvent<HTMLSelectElement>) => {
    const v = e.target.value;
    setTtsOverride(v);
    writeVoiceOverride(v);
  };
  const [sttLang, setSttLang] = useState<SttLangPref>(() => readSttLangPref());
  const onSttChange = (e: React.ChangeEvent<HTMLSelectElement>) => {
    const v = e.target.value as SttLangPref;
    setSttLang(v);
    writeSttLangPref(v);
  };
  const sttLabels: Record<(typeof SUPPORTED_STT_LANGS)[number], string> = {
    en: "english",
    fi: "suomi",
    sv: "svenska",
  };
  return (
    <section css={{ display: "flex", flexDirection: "column", gap: 14 }}>
      <h2
        css={{
          ...theme.typography.h3,
          color: theme.colors.text.main,
          margin: 0,
        }}
      >
        voice
      </h2>
      {sttAvailable && (
        <Row
          label="dictation language"
          detail={
            <span
              css={{
                ...theme.typography.body2,
                color: theme.colors.text.muted,
              }}
            >
              whisper guesses language from the audio, but short chat utterances confuse it. auto
              follows your browser locale; pick a specific one if dictation keeps landing in the
              wrong tongue.
            </span>
          }
          theme={theme}
        >
          <select
            value={sttLang}
            onChange={onSttChange}
            css={{
              ...theme.typography.body2,
              padding: "5px 8px",
              borderRadius: 4,
              border: `1px solid ${theme.colors.border}`,
              background: theme.colors.background.main,
              color: theme.colors.text.main,
              cursor: "pointer",
              outline: "none",
            }}
          >
            <option value="auto">auto (browser locale)</option>
            {SUPPORTED_STT_LANGS.map((code) => (
              <option key={code} value={code}>
                {sttLabels[code]} · {code}
              </option>
            ))}
          </select>
        </Row>
      )}
      {ttsAvailable && (
        <Row
          label="read-aloud voice"
          detail={
            <span
              css={{
                ...theme.typography.body2,
                color: theme.colors.text.muted,
              }}
            >
              auto picks english / finnish based on the message; override here to force a specific
              voice.
            </span>
          }
          theme={theme}
        >
          <select
            value={ttsOverride}
            onChange={onTtsChange}
            css={{
              ...theme.typography.body2,
              padding: "5px 8px",
              borderRadius: 4,
              border: `1px solid ${theme.colors.border}`,
              background: theme.colors.background.main,
              color: theme.colors.text.main,
              cursor: "pointer",
              outline: "none",
            }}
          >
            <option value="auto">auto-detect</option>
            {voices.map((v) => (
              <option key={v.slug} value={v.slug}>
                {v.nameNative === v.nameEnglish
                  ? `${v.nameNative} · ${v.slug}`
                  : `${v.nameNative} (${v.nameEnglish}) · ${v.slug}`}
              </option>
            ))}
          </select>
        </Row>
      )}
    </section>
  );
};

const AccountSection = ({ me, theme }: { me: Me; theme: Theme }) => (
  <section css={{ display: "flex", flexDirection: "column", gap: 14 }}>
    <h2
      css={{
        ...theme.typography.h3,
        color: theme.colors.text.main,
        margin: 0,
      }}
    >
      account
    </h2>
    <DeleteAccountRow me={me} theme={theme} />
  </section>
);

const Row = ({
  label,
  detail,
  theme,
  children,
}: {
  label: React.ReactNode;
  detail?: React.ReactNode;
  theme: Theme;
  children?: React.ReactNode;
}) => (
  <div
    css={{
      display: "flex",
      alignItems: "center",
      justifyContent: "space-between",
      gap: 16,
      padding: "12px 0",
      borderTop: `1px solid ${theme.colors.border}`,
      "&:first-of-type": { borderTop: "none" },
    }}
  >
    <div
      css={{
        display: "flex",
        flexDirection: "column",
        gap: 2,
        flex: 1,
        minWidth: 0,
      }}
    >
      <div
        css={{
          ...theme.typography.body1,
          color: theme.colors.text.main,
        }}
      >
        {label}
      </div>
      {detail && <div>{detail}</div>}
    </div>
    {children && <div css={{ flexShrink: 0 }}>{children}</div>}
  </div>
);

const DeleteAccountRow = ({ me, theme }: { me: Me; theme: Theme }) => {
  const [confirming, setConfirming] = useState(false);
  const [confirm, setConfirm] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const canFire = confirm.trim() === me.username && !busy;

  const handleDelete = async () => {
    if (!canFire) return;
    setBusy(true);
    setError(null);
    try {
      await api.deleteMe();
    } catch (e) {
      setBusy(false);
      setError(String(e));
      return;
    }
    window.location.assign("/");
  };

  const cancel = () => {
    setConfirming(false);
    setConfirm("");
    setError(null);
  };

  return (
    <div css={{ display: "flex", flexDirection: "column", gap: 10 }}>
      <Row
        label="delete account"
        detail={
          <span
            css={{
              ...theme.typography.body2,
              color: theme.colors.text.muted,
            }}
          >
            drops this account and every conversation, message, and attached image. cannot be
            undone.
          </span>
        }
        theme={theme}
      >
        {!confirming && (
          <button
            type="button"
            onClick={() => setConfirming(true)}
            css={dangerButton(theme, false)}
          >
            delete account
          </button>
        )}
      </Row>
      {confirming && (
        <div
          css={{
            display: "flex",
            flexDirection: "column",
            gap: 8,
            padding: "12px 14px",
            border: `1px solid ${theme.colors.error}`,
            borderRadius: theme.border.radius,
            background: theme.colors.background.light,
          }}
        >
          <label
            css={{
              ...theme.typography.caption,
              color: theme.colors.text.muted,
              display: "flex",
              flexDirection: "column",
              gap: 6,
            }}
          >
            type{" "}
            <span
              css={{
                fontFamily: theme.fonts.heading,
                color: theme.colors.text.main,
              }}
            >
              {me.username}
            </span>{" "}
            to confirm
            <input
              type="text"
              autoFocus
              value={confirm}
              onChange={(e) => setConfirm(e.target.value)}
              placeholder={me.username}
              autoComplete="off"
              spellCheck={false}
              onKeyDown={(e) => {
                if (e.key === "Enter") void handleDelete();
                else if (e.key === "Escape") cancel();
              }}
              css={{
                padding: "8px 10px",
                borderRadius: 4,
                border: `1px solid ${theme.colors.border}`,
                background: theme.colors.background.main,
                color: theme.colors.text.main,
                fontFamily: "ui-monospace, SFMono-Regular, Menlo, Monaco, monospace",
                fontSize: 13,
                outline: "none",
                "&:focus": { borderColor: theme.colors.error },
              }}
            />
          </label>
          {error && (
            <div
              css={{
                ...theme.typography.caption,
                color: theme.colors.error,
              }}
            >
              {error}
            </div>
          )}
          <div
            css={{
              display: "flex",
              justifyContent: "flex-end",
              gap: 8,
            }}
          >
            <button type="button" onClick={cancel} disabled={busy} css={neutralButton(theme)}>
              cancel
            </button>
            <button
              type="button"
              onClick={handleDelete}
              disabled={!canFire}
              css={dangerButton(theme, canFire)}
            >
              {busy ? "deleting…" : "delete"}
            </button>
          </div>
        </div>
      )}
    </div>
  );
};

const neutralButton = (theme: Theme) => ({
  ...theme.typography.body2,
  fontFamily: theme.fonts.heading,
  padding: "6px 12px",
  borderRadius: 4,
  border: `1px solid ${theme.colors.border}`,
  background: "transparent",
  color: theme.colors.text.main,
  cursor: "pointer",
  "&:hover": { background: theme.colors.background.main },
  "&:disabled": { opacity: 0.5, cursor: "default" },
});

const dangerButton = (theme: Theme, active: boolean) => ({
  ...theme.typography.body2,
  fontFamily: theme.fonts.heading,
  padding: "6px 12px",
  borderRadius: 4,
  border: `1px solid ${theme.colors.error}`,
  background: active ? theme.colors.error : "transparent",
  color: active ? theme.colors.onAccent : theme.colors.error,
  cursor: "pointer",
  transition: "background 120ms ease, color 120ms ease",
  "&:hover": active ? { filter: "brightness(0.95)" } : undefined,
  "&:disabled": { opacity: 0.5, cursor: "default" },
});

export const Route = createFileRoute("/settings")({
  component: SettingsView,
});
