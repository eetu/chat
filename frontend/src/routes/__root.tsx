import { useTheme } from "@emotion/react";
import { createRootRoute, Outlet, useLocation } from "@tanstack/react-router";
import { Menu } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { useMediaQuery } from "usehooks-ts";

import HealthBanner from "../components/HealthBanner";
import LoginGate from "../components/LoginGate";
import SearchPalette from "../components/SearchPalette";
import Sidebar from "../components/Sidebar";

/** Whether the sidebar is folded on desktop: a global pref, so it survives
 *  reloads. The mobile drawer always starts closed. */
const SIDEBAR_KEY = "chat:sidebar";
const readSidebarPref = () => {
  try {
    return window.localStorage.getItem(SIDEBAR_KEY) !== "hidden";
  } catch {
    return true;
  }
};
const writeSidebarPref = (open: boolean) => {
  try {
    window.localStorage.setItem(SIDEBAR_KEY, open ? "shown" : "hidden");
  } catch {
    // private mode: the app forgets
  }
};

const RootLayout = () => {
  const theme = useTheme();
  const isMobile = useMediaQuery("(max-width: 600px)");

  // single visibility flag. desktop: the saved pref, open inline by default; mobile: closed.
  const [open, setOpenState] = useState(() => !isMobile && readSidebarPref());
  const setOpen = useCallback(
    (next: boolean) => {
      setOpenState(next);
      if (!isMobile) writeSidebarPref(next);
    },
    [isMobile],
  );
  const openRef = useRef(open);
  openRef.current = open;
  const [searchOpen, setSearchOpen] = useState(false);
  const location = useLocation();
  const [lastMobile, setLastMobile] = useState(isMobile);
  const [lastPath, setLastPath] = useState(location.pathname);

  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      // ⌘K (mac) / ctrl+K (everywhere else) toggles the search palette
      // from any route. Ignore the binding while a contenteditable or
      // input has focus on iOS so typing the literal "k" keeps working.
      if (e.key.toLowerCase() === "k" && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        setSearchOpen((v) => !v);
      }
      // ⌘B / ctrl+B folds the sidebar, as in VS Code. Not behind a dialog.
      if (e.key.toLowerCase() === "b" && (e.metaKey || e.ctrlKey) && !e.shiftKey) {
        if (document.querySelector("[aria-modal='true']")) return;
        e.preventDefault();
        setOpen(!openRef.current);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [setOpen]);

  // crossing the breakpoint resets to layout default; route change closes
  // the drawer on mobile. Done during render so React can batch with the
  // commit and skip the wasted second render of an effect-based version.
  if (lastMobile !== isMobile) {
    setLastMobile(isMobile);
    setLastPath(location.pathname);
    setOpenState(!isMobile && readSidebarPref());
  } else if (lastPath !== location.pathname) {
    setLastPath(location.pathname);
    if (isMobile) setOpenState(false);
  }

  return (
    <LoginGate>
      <div
        css={{
          display: "flex",
          width: "100%",
          height: "100%",
          background: theme.colors.body,
          position: "relative",
        }}
      >
        {/* desktop: inline, hidden when collapsed.
            mobile: fixed off-canvas drawer, transforms in/out. */}
        <div
          css={{
            position: isMobile ? "fixed" : "static",
            zIndex: 20,
            top: 0,
            bottom: 0,
            left: 0,
            transform: isMobile && !open ? "translateX(-100%)" : "translateX(0)",
            transition: "transform 200ms ease",
            boxShadow: isMobile && open ? "rgba(0,0,0,0.25) 0 0 24px" : "none",
            display: !isMobile && !open ? "none" : "flex",
          }}
        >
          <Sidebar onClose={() => setOpen(false)} onOpenSearch={() => setSearchOpen(true)} />
        </div>

        {isMobile && open && (
          <div
            onClick={() => setOpen(false)}
            css={{
              position: "fixed",
              inset: 0,
              background: "rgba(0,0,0,0.4)",
              zIndex: 15,
            }}
          />
        )}

        <main
          css={{
            flex: 1,
            display: "flex",
            flexDirection: "column",
            minWidth: 0,
            width: "100%",
            position: "relative",
          }}
        >
          {!open && (
            <button
              type="button"
              aria-label="open menu"
              title="show sidebar · ⌘B"
              onClick={() => setOpen(true)}
              css={{
                position: "absolute",
                top: 12,
                left: 12,
                zIndex: 10,
                width: 36,
                height: 36,
                borderRadius: "50%",
                display: "flex",
                alignItems: "center",
                justifyContent: "center",
                border: `1px solid ${theme.colors.border}`,
                background: theme.colors.background.main,
                color: theme.colors.text.main,
                cursor: "pointer",
                boxShadow: theme.shadows.main,
                "&:hover": {
                  background: theme.colors.background.light,
                },
              }}
            >
              <Menu size={20} />
            </button>
          )}
          <HealthBanner />
          <Outlet />
        </main>
        {searchOpen && <SearchPalette onClose={() => setSearchOpen(false)} />}
      </div>
    </LoginGate>
  );
};

export const Route = createRootRoute({
  component: RootLayout,
});
