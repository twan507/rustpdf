import React, { useCallback, useEffect, useRef, useState } from "react";
import { Check, Download, RefreshCw } from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { pdfApi } from "../api/pdfApi";
import { strings, type Lang } from "../i18n/vi";
import type { HandoffStatus, UpdateInfo } from "../types";
import type { HandoffController } from "./useHandoff";
import { WhatsNew } from "./WhatsNew";

const DOWNLOAD_PAGE_URL = "https://rustpdf.twan.io.vn/";

export interface UpdateController {
  info: UpdateInfo | null;
  /** The confirmation dialog is open (self mode only). */
  confirming: boolean;
  setConfirming: (open: boolean) => void;
  check: () => Promise<void>;
  install: () => Promise<void>;
  setAuto: (on: boolean) => Promise<void>;
  setReminders: (on: boolean) => Promise<void>;
}

/** Mirrors the update state kept by the backend, which checks in the background on its own. */
export function useUpdateController(): UpdateController {
  const [info, setInfo] = useState<UpdateInfo | null>(null);
  const infoRef = useRef<UpdateInfo | null>(null);
  infoRef.current = info;
  const [confirming, setConfirming] = useState(false);

  useEffect(() => {
    let alive = true;
    let unlisten: (() => void) | undefined;
    const apply = (next: UpdateInfo) => {
      if (alive) {
        infoRef.current = next;
        setInfo(next);
      }
    };
    void (async () => {
      try {
        const fn = await listen<UpdateInfo>("update-info", (ev) => apply(ev.payload));
        if (alive) unlisten = fn;
        else fn();
        apply(await pdfApi.getUpdateInfo());
      } catch {
        // Not running inside the desktop app
      }
    })();
    return () => {
      alive = false;
      unlisten?.();
    };
  }, []);

  const check = useCallback(async () => {
    setInfo((cur) => (cur ? { ...cur, state: "checking", error: null } : cur));
    try {
      setInfo(await pdfApi.checkForUpdate());
    } catch {
      setInfo((cur) => (cur ? { ...cur, state: "error", error: "network" } : cur));
    }
  }, []);

  const install = useCallback(async () => {
    if (infoRef.current?.mode !== "service") {
      setConfirming(true);
      return;
    }
    setInfo((cur) => (cur ? { ...cur, state: "installing", quiet: false, error: null } : cur));
    try {
      await pdfApi.installUpdate();
    } catch (err) {
      const code = String(err) === "service" ? "service" : "install";
      setInfo((cur) => (cur ? { ...cur, state: "error", quiet: false, error: code } : cur));
    }
  }, []);

  useEffect(() => {
    let alive = true;
    let unlisten: (() => void) | undefined;
    void (async () => {
      try {
        const fn = await listen("update-now", () => {
          if (alive) void install();
        });
        if (alive) unlisten = fn;
        else fn();
      } catch {
        // Not running inside the desktop app
      }
    })();
    return () => {
      alive = false;
      unlisten?.();
    };
  }, [install]);

  const setAuto = useCallback(async (on: boolean) => {
    if (infoRef.current?.mode === "service") {
      try {
        setInfo(await pdfApi.setAutoUpdate(on));
      } catch {
        setInfo((cur) => (cur ? { ...cur, state: "error", error: "service" } : cur));
      }
      return;
    }
    const saved = await pdfApi.setUserPreferences({ auto_update: on });
    setInfo((cur) => (cur ? { ...cur, auto: saved.auto_update ?? on } : cur));
  }, []);

  const setReminders = useCallback(async (on: boolean) => {
    try {
      setInfo(await pdfApi.setUpdateReminders(on));
    } catch {
      setInfo((cur) => (cur ? { ...cur, reminders: on } : cur));
    }
  }, []);

  return { info, confirming, setConfirming, check, install, setAuto, setReminders };
}

const UPDATE_NOTICE_DURATION_MS = 20_000;

/** One-time status-bar notice shown after a quiet automatic update, on the user's first input. */
export const UpdateNotice: React.FC<{ lang: Lang }> = ({ lang }) => {
  const t = strings[lang];
  const [version, setVersion] = useState<string | null>(null);
  const requestedRef = useRef(false);

  useEffect(() => {
    let alive = true;
    let hideTimer: number | undefined;

    const removeListeners = () => {
      window.removeEventListener("pointermove", onFirstInput, { capture: true });
      window.removeEventListener("pointerdown", onFirstInput, { capture: true });
      window.removeEventListener("keydown", onFirstInput, { capture: true });
      window.removeEventListener("wheel", onFirstInput, { capture: true });
    };

    const onFirstInput = () => {
      if (requestedRef.current) return;
      requestedRef.current = true;
      void (async () => {
        // Windows also reports a mouse move when a window appears under a resting pointer, and
        // nobody would see the notice then.
        if (await pdfApi.getMachineIdle().catch(() => false)) {
          requestedRef.current = false;
          return;
        }
        removeListeners();
        const ver = await pdfApi.takeUpdateNotice().catch(() => null);
        if (!alive || !ver) return;
        setVersion(ver);
        hideTimer = window.setTimeout(() => {
          if (alive) setVersion(null);
        }, UPDATE_NOTICE_DURATION_MS);
      })();
    };

    if (!requestedRef.current) {
      window.addEventListener("pointermove", onFirstInput, { capture: true, passive: true });
      window.addEventListener("pointerdown", onFirstInput, { capture: true, passive: true });
      window.addEventListener("keydown", onFirstInput, { capture: true, passive: true });
      window.addEventListener("wheel", onFirstInput, { capture: true, passive: true });
    }

    return () => {
      alive = false;
      removeListeners();
      if (hideTimer !== undefined) {
        window.clearTimeout(hideTimer);
      }
    };
  }, []);

  if (!version) return null;
  return (
    <span
      className="status-pill-btn active"
      data-tool="update-notice"
      role="status"
      style={{ cursor: "default" }}
    >
      <Check size={12} />
      <span>{t.updateNotice(version)}</span>
    </span>
  );
};

/** Status-bar button/indicator for pending, installing, or installed updates. */
export const UpdatePill: React.FC<{
  lang: Lang;
  updates: UpdateController;
  handoff?: HandoffController;
}> = ({ lang, updates, handoff }) => {
  const t = strings[lang];
  const { info } = updates;
  if (!info?.new_version) return null;
  if (info.state === "installing") {
    if (info.quiet) return null;
    return (
      <span className="status-pill-btn active" data-tool="update-pill" data-state="installing" role="status">
        <RefreshCw size={12} />
        <span>{t.updateInstalling(info.new_version)}</span>
      </span>
    );
  }
  if (info.state === "installed") {
    if (info.quiet) return null;
    const hs: HandoffStatus = handoff?.status ?? "waiting_unsaved";
    if (hs === "failed") {
      return (
        <button
          type="button"
          className="status-pill-btn active"
          data-tool="update-pill"
          data-state="switch-failed"
          onClick={() => handoff?.retry()}
        >
          <RefreshCw size={12} />
          <span>{t.updateSwitchFailedPill(info.new_version)}</span>
        </button>
      );
    }
    const label =
      hs === "switching"
        ? t.updateSwitching(info.new_version)
        : hs === "waiting_busy"
        ? t.updateWaitBusy(info.new_version)
        : t.updateWaitUnsaved(info.new_version);
    return (
      <span
        className="status-pill-btn active"
        data-tool="update-pill"
        data-state={hs === "switching" ? "switching" : "installed"}
        role="status"
      >
        <Download size={12} />
        <span>{label}</span>
      </span>
    );
  }
  if (info.state !== "ready") return null;
  if (info.mode === "service" && info.auto && !info.due) return null;
  return (
    <button
      type="button"
      className="status-pill-btn active"
      data-tool="update-pill"
      onClick={() => {
        if (info.mode === "service") {
          void updates.install();
        } else {
          updates.setConfirming(true);
        }
      }}
    >
      <Download size={12} />
      <span>{t.updatePill(info.new_version)}</span>
    </button>
  );
};

export const UpdateConfirmModal: React.FC<{ lang: Lang; updates: UpdateController }> = ({
  lang,
  updates,
}) => {
  const t = strings[lang];
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const [refused, setRefused] = useState<string | null>(null);
  const { info, setConfirming } = updates;
  const lastVersionRef = useRef<string | null>(info?.new_version ?? null);
  if (info?.new_version) {
    lastVersionRef.current = info.new_version;
  }
  const version = info?.new_version ?? lastVersionRef.current;
  if (!version) return null;

  const close = () => {
    if (!busyRef.current) setConfirming(false);
  };
  const install = async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setRefused(null);
    try {
      await pdfApi.installUpdate(); // on success the app closes itself
    } catch (code) {
      const reasons: Record<string, string> = {
        unsaved: t.updateRefusedUnsaved,
        other_windows: t.updateRefusedOtherWindows,
        cancelled: t.updateRefusedCancelled,
        bad_data: t.updateRefusedDamaged,
      };
      setRefused(reasons[String(code)] ?? t.updateRefusedOther);
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  };

  return (
    <div className="modal-backdrop" onClick={close}>
      <div
        className="modal-card confirm-dialog"
        data-tool="update-confirm"
        data-busy={busy ? "true" : undefined}
        style={{ width: "min(440px, 94vw)" }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-head">
          <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
            <Download size={16} color="var(--accent)" />
            {t.updateConfirmTitle(version)}
          </span>
          <button
            type="button"
            className="icon-btn"
            data-tool="update-confirm-close"
            disabled={busy}
            onClick={close}
          >
            ✕
          </button>
        </div>
        <div className="modal-body" style={{ gap: 10, fontSize: 13, lineHeight: 1.5 }}>
          <div className="confirm-dialog-message" role={busy ? "status" : undefined}>
            {busy ? t.updateInstalling(version) : t.updateConfirmDesc}
          </div>
          {refused && (
            <div className="compress-warn-banner" role="alert">
              <span>{refused}</span>
            </div>
          )}
        </div>
        <div className="modal-foot">
          <button
            type="button"
            className="secondary-btn"
            data-tool="update-later"
            disabled={busy}
            onClick={close}
          >
            {t.updateLater}
          </button>
          <button
            type="button"
            className="primary-btn"
            data-tool="update-now"
            disabled={busy}
            onClick={() => void install()}
          >
            {t.updateNow}
          </button>
        </div>
      </div>
    </div>
  );
};

/** File menu section: installed version, manual check, automatic checks and reminders on/off. */
export const UpdatePanel: React.FC<{ lang: Lang; updates: UpdateController; onInstall: () => void }> = ({
  lang,
  updates,
  onInstall,
}) => {
  const t = strings[lang];
  const { info } = updates;
  const [showNews, setShowNews] = useState(false);
  if (!info) return null;
  if (showNews) {
    return <WhatsNew lang={lang} currentVersion={info.current_version} onBack={() => setShowNews(false)} />;
  }

  const newsButton = (
    <button type="button" className="secondary-btn" data-tool="whats-new-open" onClick={() => setShowNews(true)}>
      {t.whatsNewTitle}
    </button>
  );

  const status = () => {
    switch (info.state) {
      case "checking":
        return t.updateChecking;
      case "up_to_date":
        return t.updateUpToDate;
      case "ready":
        return t.updateReady(info.new_version ?? "");
      case "installing":
        return t.updateInstalling(info.new_version ?? "");
      case "installed":
        return t.updateInstalledReady(info.new_version ?? "");
      case "error":
        if (info.error === "network") return t.updateErrorNetwork;
        if (info.error === "service") return t.updateErrorService;
        if (info.error === "install") return t.updateErrorInstall;
        return t.updateErrorOther;
      default:
        return null;
    }
  };

  const showDownloadLink =
    info.state === "error" && (info.error === "service" || info.error === "install");
  const canInstall =
    info.state === "ready" ||
    (info.mode === "service" &&
      info.state === "error" &&
      info.error === "install" &&
      Boolean(info.new_version));

  return (
    <>
      <h3 className="backstage-section-title">{t.bsUpdateSection}</h3>
      <div className="explorer-preview-card" data-tool="update-panel">
        <div className="backstage-browse-title">{t.updateInstalledVersion(info.current_version)}</div>
        <div className="backstage-browse-sub" role="status">
          {info.enabled ? status() : t.updateUnavailable}
        </div>
        {info.enabled && showDownloadLink && (
          <a
            href={DOWNLOAD_PAGE_URL}
            data-tool="update-download-link"
            style={{ color: "var(--accent)", fontSize: 12, textDecoration: "underline", width: "fit-content" }}
            onClick={(e) => {
              e.preventDefault();
              void pdfApi.openExternalUrl(DOWNLOAD_PAGE_URL).catch(() => {});
            }}
          >
            {t.updateDownloadLink}
          </a>
        )}
        {info.enabled && (
          <>
            <div style={{ display: "flex", gap: 8 }}>
              {canInstall && (
                <button
                  type="button"
                  className="primary-btn"
                  data-tool="update-panel-install"
                  onClick={onInstall}
                >
                  <Download size={15} />
                  <span>{t.updateNow}</span>
                </button>
              )}
              <button
                type="button"
                className="secondary-btn"
                data-tool="update-check"
                disabled={info.state === "checking" || info.state === "installing"}
                onClick={() => void updates.check()}
              >
                <RefreshCw size={15} />
                <span>{t.updateCheckNow}</span>
              </button>
              {newsButton}
            </div>
            <label style={{ display: "flex", alignItems: "center", gap: 7, fontSize: 12, cursor: "pointer" }}>
              <input
                type="checkbox"
                data-tool="update-auto"
                checked={info.auto}
                onChange={(e) => void updates.setAuto(e.target.checked)}
              />
              {info.mode === "service" ? t.updateAutoLabelService : t.updateAutoLabel}
            </label>
            <label style={{ display: "flex", alignItems: "center", gap: 7, fontSize: 12, cursor: "pointer" }}>
              <input
                type="checkbox"
                data-tool="update-reminders"
                checked={info.reminders ?? true}
                onChange={(e) => void updates.setReminders(e.target.checked)}
              />
              {t.updateRemindersLabel}
            </label>
            <div className="backstage-browse-sub">{t.updatePrivacy}</div>
          </>
        )}
        {!info.enabled && <div>{newsButton}</div>}
      </div>
    </>
  );
};
