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
 * Watches for `updateInfo.state === "installed"` and switches this window to the new executable
 * only when every open tab is saved with a file path, no dialog is open, the user is not typing
 * or dragging, no tracked command is running, and 2 seconds have elapsed since the last input.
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
  const succeededVersionRef = useRef<string | null>(null);
  const failedVersionRef = useRef<string | null>(null);
  const statusRef = useRef<HandoffStatus>("idle");

  const setStatusIfChanged = useCallback((next: HandoffStatus) => {
    if (statusRef.current !== next) {
      statusRef.current = next;
      setStatus(next);
    }
  }, []);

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
    if (inFlightRef.current || succeededVersionRef.current === version) {
      setStatusIfChanged("switching");
      return;
    }
    if (failedVersionRef.current === version) {
      setStatusIfChanged("failed");
      return;
    }

    const hasUnsaved = snap.tabs.some(
      (tb) => tb.dirty || !tb.filePath || !tb.filePath.trim()
    );
    if (hasUnsaved) {
      setStatusIfChanged("waiting_unsaved");
      return;
    }

    if (
      snap.hasOpenDialog ||
      snap.isDraggingTab ||
      pointerDownRef.current ||
      hasVisibleModalBackdrop() ||
      isTypingOrEditing() ||
      isBusy()
    ) {
      setStatusIfChanged("waiting_busy");
      return;
    }

    if (Date.now() - lastInputAtRef.current < IDLE_MS) {
      setStatusIfChanged("waiting_busy");
      return;
    }

    // Re-read snapshot immediately before invoking to avoid any race with a concurrent state update.
    const latest = getSnapshotRef.current();
    if (
      latest.updateInfo?.state !== "installed" ||
      latest.updateInfo.new_version !== version ||
      latest.tabs.some((tb) => tb.dirty || !tb.filePath || !tb.filePath.trim()) ||
      latest.hasOpenDialog ||
      latest.isDraggingTab ||
      pointerDownRef.current ||
      hasVisibleModalBackdrop() ||
      isTypingOrEditing() ||
      isBusy()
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
        onFailedRef.current(version);
      });
  }, [setStatusIfChanged]);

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
