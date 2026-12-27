import { useCallback, useEffect, useRef, useState } from "react";
import { pdfApi } from "../api/pdfApi";
import type { HandoffStatus, MdViewMode, SwitchTabInput, UpdateInfo } from "../types";
import { isBusy, subscribeBusy } from "../utils/busy";

const IDLE_MS = 2000;
const POLL_MS = 250;

export interface HandoffTabSnapshot {
  docId: string;
  filePath: string | null;
  dirty: boolean;
  canUndo: boolean;
  canRedo: boolean;
  currentPage: number;
  zoom: number;
  mdViewMode?: MdViewMode | null;
}

export interface HandoffSnapshot {
  updateInfo: UpdateInfo | null;
  tabs: HandoffTabSnapshot[];
  activeDocId: string | null;
  hasOpenDialog: boolean;
  isDraggingTab: boolean;
}

export interface HandoffController {
  status: HandoffStatus;
  retry: () => void;
}

export type UnfinishedWorkReason = "unsaved" | "busy" | null;

function isTypingOrEditing(): boolean {
  if (typeof document === "undefined") return false;
  const el = document.activeElement as HTMLElement | null;
  if (
    el &&
    (el.tagName === "INPUT" ||
      el.tagName === "TEXTAREA" ||
      el.tagName === "SELECT" ||
      el.isContentEditable)
  ) {
    return true;
  }
  return Boolean(document.querySelector(".inline-on-page-editor"));
}

function hasVisibleModalBackdrop(): boolean {
  if (typeof document === "undefined") return false;
  return Boolean(document.querySelector(".modal-backdrop"));
}

/**
 * Shared unfinished-work check used by both handoff and quiet automatic installs.
 * When `includeUndoHistory` is true (quiet updates), any tab with undo/redo history counts as
 * unfinished work because switching processes does not carry undo stacks across.
 */
export function checkUnfinishedWork(
  snap: HandoffSnapshot,
  opts: { includeUndoHistory: boolean; pointerDown?: boolean }
): UnfinishedWorkReason {
  const hasUnsaved = snap.tabs.some(
    (tb) => tb.dirty || !tb.filePath || !tb.filePath.trim()
  );
  if (hasUnsaved) return "unsaved";
  if (opts.includeUndoHistory && snap.tabs.some((tb) => tb.canUndo || tb.canRedo)) {
    return "busy";
  }
  if (
    snap.hasOpenDialog ||
    snap.isDraggingTab ||
    opts.pointerDown ||
    hasVisibleModalBackdrop() ||
    isTypingOrEditing() ||
    isBusy()
  ) {
    return "busy";
  }
  return null;
}

export function hasUnfinishedWork(
  snap: HandoffSnapshot,
  opts: { includeUndoHistory: boolean; pointerDown?: boolean }
): boolean {
  return checkUnfinishedWork(snap, opts) !== null;
}

/**
 * Watches for `updateInfo.state === "installed"` and switches this window to the new executable
 * only when every open tab is saved with a file path, no dialog is open, the user is not typing
 * or dragging, no tracked command is running, and 2 seconds have elapsed since the last input.
 *
 * When `updateInfo.quiet` is true (automatic install), undo/redo history also counts as unfinished
 * work, `get_machine_idle` must return `true` immediately before switching, and waiting/failure
 * states stay silent with no notification.
 *
 * Always reads fresh state via `getSnapshot` (backed by refs) rather than render closures.
 */
export function useHandoff(
  getSnapshot: () => HandoffSnapshot,
  onSwitchFailed: (version: string) => void
): HandoffController {
  const [status, setStatus] = useState<HandoffStatus>("idle");
  const getSnapshotRef = useRef(getSnapshot);
  getSnapshotRef.current = getSnapshot;
  const onFailedRef = useRef(onSwitchFailed);
  onFailedRef.current = onSwitchFailed;

  const lastInputAtRef = useRef<number>(Date.now());
  const pointerDownRef = useRef<boolean>(false);
  const inFlightRef = useRef<boolean>(false);
  const idleCheckingRef = useRef<boolean>(false);
  const succeededVersionRef = useRef<string | null>(null);
  const failedVersionRef = useRef<string | null>(null);
  const statusRef = useRef<HandoffStatus>("idle");

  const setStatusIfChanged = useCallback((next: HandoffStatus) => {
    if (statusRef.current !== next) {
      statusRef.current = next;
      setStatus(next);
    }
  }, []);

  const performSwitch = useCallback(
    (version: string, quiet: boolean) => {
      const latest = getSnapshotRef.current();
      if (
        latest.updateInfo?.state !== "installed" ||
        latest.updateInfo.new_version !== version ||
        Boolean(latest.updateInfo.quiet) !== quiet ||
        hasUnfinishedWork(latest, {
          includeUndoHistory: quiet,
          pointerDown: pointerDownRef.current,
        }) ||
        Date.now() - lastInputAtRef.current < IDLE_MS
      ) {
        setStatusIfChanged("waiting_busy");
        return;
      }

      inFlightRef.current = true;
      setStatusIfChanged("switching");

      const payloadTabs: SwitchTabInput[] = latest.tabs.map((tb) => ({
        doc_id: tb.docId,
        path: tb.filePath as string,
        page: tb.currentPage,
        zoom: tb.zoom,
        md_view: tb.mdViewMode ?? null,
      }));
      const activeIdx = Math.max(
        0,
        latest.tabs.findIndex((tb) => tb.docId === latest.activeDocId)
      );

      void pdfApi
        .switchToNewVersion(payloadTabs, activeIdx)
        .then(() => {
          succeededVersionRef.current = version;
          inFlightRef.current = false;
        })
        .catch((err) => {
          inFlightRef.current = false;
          if (String(err) === "changed") {
            lastInputAtRef.current = Date.now();
            setStatusIfChanged("waiting_busy");
            return;
          }
          failedVersionRef.current = version;
          setStatusIfChanged("failed");
          if (!quiet) {
            onFailedRef.current(version);
          }
        });
    },
    [setStatusIfChanged]
  );

  const evaluate = useCallback(() => {
    const snap = getSnapshotRef.current();
    const info = snap.updateInfo;
    if (info?.state !== "installed" || !info.new_version) {
      if (!inFlightRef.current) {
        succeededVersionRef.current = null;
        failedVersionRef.current = null;
        setStatusIfChanged("idle");
      }
      return;
    }

    const version = info.new_version;
    const quiet = Boolean(info.quiet);
    if (inFlightRef.current || succeededVersionRef.current === version) {
      setStatusIfChanged("switching");
      return;
    }
    if (failedVersionRef.current === version) {
      setStatusIfChanged("failed");
      return;
    }

    const reason = checkUnfinishedWork(snap, {
      includeUndoHistory: quiet,
      pointerDown: pointerDownRef.current,
    });
    if (reason === "unsaved") {
      setStatusIfChanged("waiting_unsaved");
      return;
    }
    if (reason === "busy" || Date.now() - lastInputAtRef.current < IDLE_MS) {
      setStatusIfChanged("waiting_busy");
      return;
    }

    if (quiet) {
      if (idleCheckingRef.current) return;
      idleCheckingRef.current = true;
      void pdfApi
        .getMachineIdle()
        .then((machineIdle) => {
          idleCheckingRef.current = false;
          if (!machineIdle) {
            setStatusIfChanged("waiting_busy");
            return;
          }
          performSwitch(version, true);
        })
        .catch(() => {
          idleCheckingRef.current = false;
          setStatusIfChanged("waiting_busy");
        });
      return;
    }

    performSwitch(version, false);
  }, [performSwitch, setStatusIfChanged]);

  useEffect(() => {
    const touch = () => {
      lastInputAtRef.current = Date.now();
    };
    const onDown = () => {
      pointerDownRef.current = true;
      lastInputAtRef.current = Date.now();
    };
    const onUp = () => {
      pointerDownRef.current = false;
      lastInputAtRef.current = Date.now();
    };
    const onMove = (ev: MouseEvent) => {
      if (ev.buttons !== 0) pointerDownRef.current = true;
      lastInputAtRef.current = Date.now();
    };
    const onBlur = () => {
      pointerDownRef.current = false;
    };

    window.addEventListener("mousedown", onDown, { capture: true, passive: true });
    window.addEventListener("mouseup", onUp, { capture: true, passive: true });
    window.addEventListener("click", touch, { capture: true, passive: true });
    window.addEventListener("pointerdown", onDown, { capture: true, passive: true });
    window.addEventListener("pointerup", onUp, { capture: true, passive: true });
    window.addEventListener("pointercancel", onUp, { capture: true, passive: true });
    window.addEventListener("mousemove", onMove, { capture: true, passive: true });
    window.addEventListener("wheel", touch, { capture: true, passive: true });
    window.addEventListener("keydown", touch, { capture: true, passive: true });
    window.addEventListener("keyup", touch, { capture: true, passive: true });
    window.addEventListener("input", touch, { capture: true, passive: true });
    window.addEventListener("blur", onBlur);

    const unsubBusy = subscribeBusy(evaluate);
    const timer = window.setInterval(evaluate, POLL_MS);

    return () => {
      window.removeEventListener("mousedown", onDown, { capture: true });
      window.removeEventListener("mouseup", onUp, { capture: true });
      window.removeEventListener("click", touch, { capture: true });
      window.removeEventListener("pointerdown", onDown, { capture: true });
      window.removeEventListener("pointerup", onUp, { capture: true });
      window.removeEventListener("pointercancel", onUp, { capture: true });
      window.removeEventListener("mousemove", onMove, { capture: true });
      window.removeEventListener("wheel", touch, { capture: true });
      window.removeEventListener("keydown", touch, { capture: true });
      window.removeEventListener("keyup", touch, { capture: true });
      window.removeEventListener("input", touch, { capture: true });
      window.removeEventListener("blur", onBlur);
      unsubBusy();
      window.clearInterval(timer);
    };
  }, [evaluate]);

  const retry = useCallback(() => {
    failedVersionRef.current = null;
    lastInputAtRef.current = 0;
    evaluate();
  }, [evaluate]);

  return { status, retry };
}
