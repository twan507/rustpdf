import React, { useCallback, useEffect, useState } from "react";
import { Download, RefreshCw } from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { pdfApi } from "../api/pdfApi";
import { strings, type Lang } from "../i18n/vi";
import type { UpdateInfo } from "../types";

export interface UpdateController {
  info: UpdateInfo | null;
  /** The confirmation dialog is open. */
  confirming: boolean;
  setConfirming: (open: boolean) => void;
  check: () => Promise<void>;
  setAuto: (on: boolean) => Promise<void>;
}

/** Mirrors the update state kept by the backend, which checks in the background on its own. */
export function useUpdateController(): UpdateController {
  const [info, setInfo] = useState<UpdateInfo | null>(null);
  const [confirming, setConfirming] = useState(false);

  useEffect(() => {
    let alive = true;
    let unlisten: (() => void) | undefined;
    const apply = (next: UpdateInfo) => {
      if (alive) setInfo(next);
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
    setInfo((cur) => (cur ? { ...cur, state: "checking" } : cur));
    try {
      setInfo(await pdfApi.checkForUpdate());
    } catch {
      setInfo((cur) => (cur ? { ...cur, state: "error", error: "network" } : cur));
    }
  }, []);

  const setAuto = useCallback(async (on: boolean) => {
    const saved = await pdfApi.setUserPreferences({ auto_update: on });
    setInfo((cur) => (cur ? { ...cur, auto: saved.auto_update ?? on } : cur));
  }, []);

  return { info, confirming, setConfirming, check, setAuto };
}

/** Status-bar button that only exists while a verified installer is waiting. */
export const UpdatePill: React.FC<{ lang: Lang; updates: UpdateController }> = ({ lang, updates }) => {
  const t = strings[lang];
  const { info } = updates;
  if (info?.state !== "ready" || !info.new_version) return null;
  return (
    <button
      type="button"
      className="status-pill-btn active"
      data-tool="update-pill"
      onClick={() => updates.setConfirming(true)}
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
  const [refused, setRefused] = useState<string | null>(null);
  const { info, setConfirming } = updates;
  if (!info?.new_version) return null;

  const close = () => {
    if (!busy) setConfirming(false);
  };
  const install = async () => {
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
      setBusy(false);
    }
  };

  return (
    <div className="modal-backdrop" onClick={close}>
      <div
        className="modal-card"
        data-tool="update-confirm"
        style={{ width: "min(440px, 94vw)" }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-head">
          <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
            <Download size={16} color="var(--accent)" />
            {t.updateConfirmTitle(info.new_version)}
          </span>
          <button type="button" className="icon-btn" onClick={close}>
            ✕
          </button>
        </div>
        <div className="modal-body" style={{ gap: 10, fontSize: 13, lineHeight: 1.5 }}>
          <div>{t.updateConfirmDesc}</div>
          {refused && (
            <div className="compress-warn-banner" role="alert">
              <span>{refused}</span>
            </div>
          )}
        </div>
        <div className="modal-foot">
          <button type="button" className="secondary-btn" data-tool="update-later" onClick={close}>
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

/** File menu section: installed version, manual check, automatic checks on/off. */
export const UpdatePanel: React.FC<{ lang: Lang; updates: UpdateController; onInstall: () => void }> = ({
  lang,
  updates,
  onInstall,
}) => {
  const t = strings[lang];
  const { info } = updates;
  if (!info) return null;

  const status = () => {
    switch (info.state) {
      case "checking":
        return t.updateChecking;
      case "up_to_date":
        return t.updateUpToDate;
      case "ready":
        return t.updateReady(info.new_version ?? "");
      case "error":
        return info.error === "network" ? t.updateErrorNetwork : t.updateErrorOther;
      default:
        return null;
    }
  };

  return (
    <>
      <h3 className="backstage-section-title">{t.bsUpdateSection}</h3>
      <div className="explorer-preview-card" data-tool="update-panel">
        <div className="backstage-browse-title">{t.updateInstalledVersion(info.current_version)}</div>
        <div className="backstage-browse-sub" role="status">
          {info.enabled ? status() : t.updateUnavailable}
        </div>
        {info.enabled && (
          <>
            <div style={{ display: "flex", gap: 8 }}>
              {info.state === "ready" && (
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
                disabled={info.state === "checking"}
                onClick={() => void updates.check()}
              >
                <RefreshCw size={15} />
                <span>{t.updateCheckNow}</span>
              </button>
            </div>
            <label style={{ display: "flex", alignItems: "center", gap: 7, fontSize: 12, cursor: "pointer" }}>
              <input
                type="checkbox"
                data-tool="update-auto"
                checked={info.auto}
                onChange={(e) => void updates.setAuto(e.target.checked)}
              />
              {t.updateAutoLabel}
            </label>
            <div className="backstage-browse-sub">{t.updatePrivacy}</div>
          </>
        )}
      </div>
    </>
  );
};
