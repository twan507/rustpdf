import { invoke, type InvokeArgs } from "@tauri-apps/api/core";

const BACKGROUND_CMDS = new Set([
  "check_markdown_disk_changed",
  "probe_tab_drop_target",
  "clear_tab_drop_preview",
  "extract_page_text",
  "get_page_text_map",
  "get_page_image_text_map",
  "take_pending_imported_tabs",
  "set_window_theme",
  "read_image_thumb_png",
  "verify_pdf_signatures",
  "resume_window_ready",
  "switch_to_new_version",
  "set_window_busy",
  "take_update_notice",
]);

export function isBackgroundCommand(cmd: string): boolean {
  return (
    cmd.startsWith("render_") ||
    cmd.startsWith("get_") ||
    cmd.startsWith("list_") ||
    BACKGROUND_CMDS.has(cmd)
  );
}

let inFlightCount = 0;
const listeners = new Set<() => void>();

function notifyListeners(): void {
  for (const fn of listeners) {
    try {
      fn();
    } catch {
      // Ignore listener errors so command completion is never disrupted.
    }
  }
}

export function isBusy(): boolean {
  return inFlightCount > 0;
}

export function activeBusyCount(): number {
  return inFlightCount;
}

export function subscribeBusy(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function trackPromise<T>(promise: Promise<T>): Promise<T> {
  const wasBusy = inFlightCount > 0;
  inFlightCount += 1;
  if (!wasBusy) notifyListeners();
  return promise.finally(() => {
    inFlightCount = Math.max(0, inFlightCount - 1);
    if (inFlightCount === 0) notifyListeners();
  });
}

export function invokeTracked<T>(cmd: string, args?: InvokeArgs): Promise<T> {
  const promise = invoke<T>(cmd, args);
  if (isBackgroundCommand(cmd)) {
    return promise;
  }
  return trackPromise(promise);
}
