import { useEffect, useRef } from "react";
import { pdfApi } from "../api/pdfApi";
import type { UpdateInfo } from "../types";
import { hasUnfinishedWork, type HandoffSnapshot } from "./useHandoff";

const BUSY_POLL_MS = 5_000;
const DUE_POLL_MS = 30_000;

/**
 * Coordinates quiet automatic installs for an open window when `mode === "service"`, `auto` is on,
 * and `state === "ready"`.
 *
 * - Every 5 seconds (and immediately on entering `ready`), reports whether this window has
 *   unfinished work via `set_window_busy` whenever the value changes.
 * - Every 30 seconds, when this window has no unfinished work, asks `get_auto_install_due`; if true,
 *   re-checks unfinished work and requests `install_update` with `auto: true`.
 * - Leaving `ready` clears the window busy mutex via `set_window_busy(false)`.
 * - Errors are ignored silently.
 */
export function useQuietInstall(
  getSnapshot: () => HandoffSnapshot,
  updateInfo: UpdateInfo | null
): void {
  const getSnapshotRef = useRef(getSnapshot);
  getSnapshotRef.current = getSnapshot;

  const active =
    updateInfo?.mode === "service" &&
    Boolean(updateInfo.auto) &&
    updateInfo.state === "ready";

  useEffect(() => {
    if (!active) return;

    let alive = true;
    let pointerDown = false;
    let lastBusy: boolean | null = null;
    let inFlight = false;
    let installRequested = false;

    const onDown = () => {
      pointerDown = true;
    };
    const onUp = () => {
      pointerDown = false;
    };
    const onMove = (ev: MouseEvent) => {
      if (ev.buttons !== 0) pointerDown = true;
    };

    const syncBusy = (): boolean => {
      const busy = hasUnfinishedWork(getSnapshotRef.current(), {
        includeUndoHistory: true,
        pointerDown,
      });
      if (busy !== lastBusy) {
        lastBusy = busy;
        void pdfApi.setWindowBusy(busy).catch(() => {});
      }
      return busy;
    };

    const checkAndInstall = async () => {
      if (!alive || inFlight || installRequested) return;
      if (syncBusy()) return;
      inFlight = true;
      try {
        const due = await pdfApi.getAutoInstallDue();
        if (!alive || !due) return;
        const latest = getSnapshotRef.current();
        if (
          latest.updateInfo?.mode !== "service" ||
          !latest.updateInfo.auto ||
          latest.updateInfo.state !== "ready"
        ) {
          return;
        }
        if (syncBusy()) return;
        await pdfApi.installUpdate(true);
        installRequested = true;
      } catch {
        // Quiet automatic installs stay silent on errors.
      } finally {
        inFlight = false;
      }
    };

    window.addEventListener("mousedown", onDown, { capture: true, passive: true });
    window.addEventListener("mouseup", onUp, { capture: true, passive: true });
    window.addEventListener("pointerdown", onDown, { capture: true, passive: true });
    window.addEventListener("pointerup", onUp, { capture: true, passive: true });
    window.addEventListener("pointercancel", onUp, { capture: true, passive: true });
    window.addEventListener("mousemove", onMove, { capture: true, passive: true });
    window.addEventListener("blur", onUp);

    syncBusy();
    const busyTimer = window.setInterval(() => {
      syncBusy();
    }, BUSY_POLL_MS);
    const dueTimer = window.setInterval(() => {
      void checkAndInstall();
    }, DUE_POLL_MS);

    return () => {
      alive = false;
      window.clearInterval(busyTimer);
      window.clearInterval(dueTimer);
      window.removeEventListener("mousedown", onDown, { capture: true });
      window.removeEventListener("mouseup", onUp, { capture: true });
      window.removeEventListener("pointerdown", onDown, { capture: true });
      window.removeEventListener("pointerup", onUp, { capture: true });
      window.removeEventListener("pointercancel", onUp, { capture: true });
      window.removeEventListener("mousemove", onMove, { capture: true });
      window.removeEventListener("blur", onUp);
      void pdfApi.setWindowBusy(false).catch(() => {});
    };
  }, [active]);
}
