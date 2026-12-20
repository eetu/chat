import { useTheme } from "@emotion/react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

import { closeMenu, type MenuItem, useMenu } from "../menu";

/** Text fields keep the browser's menu, and so do the reading surfaces —
 *  message bodies, where copy, look up and open-link are the verbs people
 *  want. Everything else gets the app's menu or none. */
const BROWSER_MENU =
  "input, textarea, [contenteditable=''], [contenteditable='true'], [data-browser-menu]";

/**
 * The app's one context menu, rendered once in `Root` above everything so no
 * panel clips it. Also owns the window-level browser-menu policy.
 */
const MenuHost = () => {
  const theme = useTheme();
  const menu = useMenu();
  const panel = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ x: number; y: number } | null>(null);
  const [active, setActiveState] = useState(-1);
  const activeRef = useRef(-1);
  const setActive = useCallback((i: number) => {
    activeRef.current = i;
    setActiveState(i);
  }, []);

  useEffect(() => {
    const onContext = (e: MouseEvent) => {
      if (e.target instanceof Element && e.target.closest(BROWSER_MENU)) return;
      e.preventDefault();
    };
    window.addEventListener("contextmenu", onContext);
    return () => window.removeEventListener("contextmenu", onContext);
  }, []);

  useLayoutEffect(() => {
    if (!menu || !panel.current) {
      setPos(null);
      return;
    }
    const { width, height } = panel.current.getBoundingClientRect();
    setPos({
      x: Math.max(8, Math.min(menu.x, window.innerWidth - width - 8)),
      y: menu.y + height > window.innerHeight - 8 ? Math.max(8, menu.y - height) : menu.y,
    });
    setActive(-1);
    panel.current.focus();
  }, [menu, setActive]);

  useEffect(() => {
    if (!menu) return;
    const enabled = menu.items.map((item, i) => (item.disabled ? -1 : i)).filter((i) => i >= 0);
    const run = (item: MenuItem | undefined) => {
      if (!item || item.disabled) return;
      closeMenu();
      item.onSelect();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") closeMenu();
      else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        const step = e.key === "ArrowDown" ? 1 : -1;
        const at = enabled.indexOf(activeRef.current);
        const from = at < 0 && step < 0 ? 0 : at;
        setActive(enabled[(from + step + enabled.length) % enabled.length] ?? -1);
      } else if (e.key === "Enter") run(menu.items[activeRef.current]);
      else if (e.key !== "Tab") return;
      e.preventDefault();
      e.stopImmediatePropagation();
    };
    const onPointer = (e: PointerEvent) => {
      if (!panel.current?.contains(e.target as Node)) closeMenu();
    };
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("pointerdown", onPointer, true);
    window.addEventListener("resize", closeMenu);
    window.addEventListener("blur", closeMenu);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("pointerdown", onPointer, true);
      window.removeEventListener("resize", closeMenu);
      window.removeEventListener("blur", closeMenu);
    };
  }, [menu, setActive]);

  if (!menu) return null;
  return createPortal(
    <div
      ref={panel}
      role="menu"
      aria-label={menu.title}
      tabIndex={-1}
      onContextMenu={(e) => e.preventDefault()}
      css={{
        position: "fixed",
        left: pos?.x ?? menu.x,
        top: pos?.y ?? menu.y,
        visibility: pos ? "visible" : "hidden",
        zIndex: 90,
        minWidth: 180,
        maxWidth: 280,
        padding: 4,
        background: theme.colors.background.main,
        borderRadius: theme.border.radius,
        boxShadow: theme.mode === "dark" ? "rgba(0, 0, 0, 0.6) 0 4px 16px" : theme.shadows.main,
        outline: "none",
        fontFamily: theme.fonts.body,
      }}
    >
      <div
        css={{
          ...theme.typography.caption,
          color: theme.colors.text.muted,
          padding: "4px 10px 6px",
          whiteSpace: "nowrap",
          overflow: "hidden",
          textOverflow: "ellipsis",
        }}
      >
        {menu.title}
      </div>
      {menu.items.map((item, i) => (
        <button
          key={item.label}
          type="button"
          role="menuitem"
          aria-disabled={!!item.disabled}
          title={item.disabled}
          onPointerEnter={() => !item.disabled && setActive(i)}
          onClick={() => {
            if (item.disabled) return;
            closeMenu();
            item.onSelect();
          }}
          css={{
            display: "flex",
            width: "100%",
            alignItems: "baseline",
            justifyContent: "space-between",
            gap: 16,
            padding: "6px 10px",
            border: "none",
            borderRadius: 4,
            background: i === active ? theme.colors.activity.onSoft : "transparent",
            color: item.disabled
              ? theme.colors.text.muted
              : item.destructive
                ? theme.colors.error
                : theme.colors.text.main,
            opacity: item.disabled ? 0.6 : 1,
            cursor: item.disabled ? "default" : "pointer",
            textAlign: "left",
            ...theme.typography.body2,
          }}
        >
          <span>{item.label}</span>
          {(item.disabled ?? item.hint) && (
            <span css={{ ...theme.typography.caption, color: theme.colors.text.muted }}>
              {item.disabled ?? item.hint}
            </span>
          )}
        </button>
      ))}
    </div>,
    document.body,
  );
};

export default MenuHost;
