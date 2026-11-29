import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";
import { messageOf } from "./api";

export function FullscreenWindowControls({ report }: { report: (message: string) => void }) {
  const [fullscreen, setFullscreen] = useState(false);
  const [pending, setPending] = useState(false);

  useEffect(() => {
    if (!isTauri() || !navigator.platform.startsWith("Mac")) return;
    const appWindow = getCurrentWindow();
    let disposed = false;
    async function update() {
      const next = await appWindow.isFullscreen();
      if (!disposed) setFullscreen(next);
    }
    const subscription = appWindow.onResized(() => void update().catch(() => {}));
    void subscription.then(update).catch(() => {});
    return () => {
      disposed = true;
      void subscription.then((unlisten) => unlisten()).catch(() => {});
    };
  }, []);

  async function perform(action: "close" | "minimize" | "restore") {
    const appWindow = getCurrentWindow();
    setPending(true);
    try {
      if (action === "close") {
        await appWindow.close();
        return;
      }
      await appWindow.setFullscreen(false);
      if (action === "minimize") {
        // AppKit cannot minimize the window while its full-screen transition is active.
        for (let attempt = 0; attempt < 25; attempt++) {
          await new Promise((resolve) => window.setTimeout(resolve, 100));
          if (await appWindow.isFullscreen()) continue;
          await appWindow.minimize();
          if (await appWindow.isMinimized()) return;
        }
        throw new Error("The window could not be minimized.");
      }
    } catch (error) {
      report(messageOf(error));
    } finally {
      setPending(false);
    }
  }

  if (!fullscreen) return null;
  return <div className="fullscreen-window-controls" role="group" aria-label="Window controls">
    <button type="button" className="window-close" disabled={pending} aria-label="Close window" title="Close window"
      onClick={() => void perform("close")}><span aria-hidden="true">×</span></button>
    <button type="button" className="window-minimize" disabled={pending} aria-label="Minimize window" title="Minimize window"
      onClick={() => void perform("minimize")}><span aria-hidden="true">−</span></button>
    <button type="button" className="window-restore" disabled={pending} aria-label="Exit full screen" title="Exit full screen"
      onClick={() => void perform("restore")}><span aria-hidden="true">⤢</span></button>
  </div>;
}
