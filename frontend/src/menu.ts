import { useSyncExternalStore } from "react";

/**
 * The app's one context menu (halo-interaction): rows answer right-click with
 * it, and every "⋯" button opens the same items. `MenuHost` renders it once at
 * the root; call sites only describe it.
 */
export type MenuItem = {
  label: string;
  onSelect: () => void;
  /** A fact — a size, a count — never prose re-explaining the label. */
  hint?: string;
  /** Why the item can't run now. A disabled item stays in the menu, greyed. */
  disabled?: string;
  destructive?: boolean;
};

export type MenuState = {
  x: number;
  y: number;
  /** The subject, shown as the menu's heading. */
  title: string;
  items: MenuItem[];
};

let state: MenuState | null = null;
const listeners = new Set<() => void>();
const emit = () => {
  for (const l of listeners) l();
};

/** Open at the pointer (a contextmenu event) or under an element (a ⋯ button). */
export const openMenu = (
  at: { clientX: number; clientY: number } | Element,
  title: string,
  items: MenuItem[],
) => {
  if (at instanceof Element) {
    const r = at.getBoundingClientRect();
    state = { x: r.left, y: r.bottom + 4, title, items };
  } else {
    state = { x: at.clientX, y: at.clientY, title, items };
  }
  emit();
};

export const closeMenu = () => {
  if (!state) return;
  state = null;
  emit();
};

const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => listeners.delete(l);
};

export const useMenu = () => useSyncExternalStore(subscribe, () => state);
