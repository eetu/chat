import { useTheme } from "@emotion/react";
import { X } from "lucide-react";
import { type ReactNode, useEffect, useRef } from "react";
import { createPortal } from "react-dom";

type Props = {
  title: string;
  onClose: () => void;
  /** Enter runs this, unless focus is on a button (which acts as itself) or in a textarea. */
  onConfirm?: () => void;
  footer?: ReactNode;
  /** Panel width; it never exceeds the viewport less a gutter. */
  width?: string;
  children?: ReactNode;
};

const FOCUSABLE = "input, select, textarea, button, [href], [tabindex]:not([tabindex='-1'])";

/**
 * The one dialog (halo-design's `.halo-dialog`): a veil, and a panel in three
 * regions where only the body scrolls, so the title and close button never
 * scroll away. Keys are bound at the window — a listener on the veil misses
 * every key once a click lands in the panel. Escape cancels, Enter confirms,
 * and keys aimed outside the panel go nowhere.
 */
const Modal = ({ title, onClose, onConfirm, footer, width = "26rem", children }: Props) => {
  const theme = useTheme();
  const panel = useRef<HTMLElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const foot = useRef<HTMLElement>(null);
  const handlers = useRef({ onClose, onConfirm });
  handlers.current = { onClose, onConfirm };

  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const first =
      body.current?.querySelector<HTMLElement>("input, select, textarea") ??
      foot.current?.querySelector<HTMLElement>("button") ??
      panel.current?.querySelector<HTMLElement>("button");
    first?.focus();
    const overflow = document.body.style.overflow;
    document.body.style.overflow = "hidden";

    const onKey = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const inside = !!target && !!panel.current?.contains(target);
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopImmediatePropagation();
        handlers.current.onClose();
      } else if (e.key === "Enter" && !e.shiftKey && !e.metaKey && !e.ctrlKey && !e.altKey) {
        const tag = target?.tagName;
        if (!handlers.current.onConfirm || tag === "BUTTON" || tag === "TEXTAREA") return;
        e.preventDefault();
        e.stopImmediatePropagation();
        handlers.current.onConfirm();
      } else if (e.key === "Tab" && panel.current) {
        const items = [...panel.current.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(
          (el) => !el.hasAttribute("disabled"),
        );
        if (items.length === 0) return;
        const at = items.indexOf(document.activeElement as HTMLElement);
        const next = e.shiftKey
          ? at <= 0
            ? items.length - 1
            : at - 1
          : at === items.length - 1
            ? 0
            : at + 1;
        e.preventDefault();
        items[next].focus();
      } else if (!inside) {
        e.stopImmediatePropagation();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      document.body.style.overflow = overflow;
      previous?.focus?.();
    };
  }, []);

  const pad = theme.cardPadding;
  return createPortal(
    <>
      <div
        aria-hidden
        onClick={onClose}
        css={{ position: "fixed", inset: 0, zIndex: 80, background: "rgb(0 0 0 / 35%)" }}
      />
      <section
        ref={panel}
        role="dialog"
        aria-modal="true"
        aria-label={title}
        css={{
          position: "fixed",
          top: "50%",
          left: "50%",
          transform: "translate(-50%, -50%)",
          zIndex: 81,
          display: "flex",
          flexDirection: "column",
          width: `min(${width}, calc(100vw - 2rem))`,
          maxHeight: "calc(100dvh - 2rem)",
          background: theme.colors.background.main,
          color: theme.colors.text.main,
          borderRadius: theme.border.radius,
          boxShadow: theme.shadows.main,
        }}
      >
        <header
          css={{
            flex: "none",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            padding: pad,
            paddingBottom: "0.75rem",
          }}
        >
          <h2 css={{ margin: 0, fontFamily: theme.fonts.heading, fontSize: 16, fontWeight: 500 }}>
            {title}
          </h2>
          <button
            type="button"
            aria-label="close"
            onClick={onClose}
            tabIndex={-1}
            css={{
              display: "flex",
              padding: 4,
              border: "none",
              borderRadius: 4,
              background: "transparent",
              color: theme.colors.text.muted,
              cursor: "pointer",
              "&:hover": { color: theme.colors.text.main },
            }}
          >
            <X size={18} />
          </button>
        </header>
        <div
          ref={body}
          css={{
            flex: 1,
            minHeight: 0,
            overflowY: "auto",
            padding: `0 ${pad}`,
            ...theme.typography.body2,
            lineHeight: 1.5,
            ...(footer ? {} : { paddingBottom: `calc(${pad} + env(safe-area-inset-bottom))` }),
          }}
        >
          {children}
        </div>
        {footer && (
          <footer
            ref={foot}
            css={{
              flex: "none",
              display: "flex",
              justifyContent: "flex-end",
              gap: 8,
              padding: pad,
              paddingTop: "0.75rem",
              paddingBottom: `calc(${pad} + env(safe-area-inset-bottom))`,
            }}
          >
            {footer}
          </footer>
        )}
      </section>
    </>,
    document.body,
  );
};

export default Modal;
