import { useSyncExternalStore } from "react";

/**
 * The in-app replacement for `window.confirm`, for the few things undo can't
 * take back. `ConfirmHost` renders the dialog once at the root.
 */
export type ConfirmRequest = {
  title: string;
  body?: string;
  confirmLabel: string;
  destructive?: boolean;
};

type Pending = ConfirmRequest & { resolve: (ok: boolean) => void };

let pending: Pending | null = null;
const listeners = new Set<() => void>();
const emit = () => {
  for (const l of listeners) l();
};

/** Resolves true on confirm, false on cancel. A second request cancels the first. */
export const askConfirm = (request: ConfirmRequest) =>
  new Promise<boolean>((resolve) => {
    pending?.resolve(false);
    pending = { ...request, resolve };
    emit();
  });

export const settleConfirm = (ok: boolean) => {
  const p = pending;
  pending = null;
  emit();
  p?.resolve(ok);
};

const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => listeners.delete(l);
};

export const useConfirm = () => useSyncExternalStore(subscribe, () => pending);
