import React, { useCallback, useEffect, useMemo, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { AlertTriangle } from "lucide-react";
import { pdfApi } from "../api/pdfApi";
import { strings, type Lang } from "../i18n/vi";
import type {
  CompressProgress,
  CompressResult,
  DocInfo,
  PdfSpaceAudit,
} from "../types";

export type TargetSizeUnit = "KB" | "MB";

const FIXED_TARGET_OPTIONS: ReadonlyArray<{ label: string; value: number; unit: TargetSizeUnit }> = [
  { label: "500 KB", value: 500, unit: "KB" },
  { label: "1 MB", value: 1, unit: "MB" },
  { label: "2 MB", value: 2, unit: "MB" },
  { label: "5 MB", value: 5, unit: "MB" },
  { label: "10 MB", value: 10, unit: "MB" },
];

export function formatSizeHuman(bytes: number): string {
  if (bytes >= 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  }
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

export function formatCompressToast(res: CompressResult, lang: Lang): string {
  const t = strings[lang];
  const beforeKb = Math.max(1, Math.round(res.original_bytes / 1024));
  const afterKb = Math.max(1, Math.round(res.compressed_bytes / 1024));
  const pct = Math.max(
    0,
    Math.round((1 - res.compressed_bytes / Math.max(1, res.original_bytes)) * 100)
  );
  if (res.output_path) {
    return t.toastCompressedSavedCopy(res.output_path, beforeKb, afterKb);
  }
  if (typeof res.target_bytes === "number" && res.target_bytes > 0) {
    const targetKb = Math.max(1, Math.round(res.target_bytes / 1024));
    return res.target_met
      ? t.toastCompressedTargetMet(beforeKb, afterKb, targetKb, pct)
      : t.toastCompressedTargetPartial(beforeKb, afterKb, targetKb);
  }
  return t.toastCompressed(beforeKb, afterKb, pct);
}

function defaultOptionForAudit(audit: PdfSpaceAudit): {
  value: number;
  unit: TargetSizeUnit;
  isCustom: boolean;
} {
  const totalMb = audit.total_bytes / (1024 * 1024);
  const totalKb = audit.total_bytes / 1024;
  if (totalMb >= 2.2) {
    return { value: 2, unit: "MB", isCustom: false };
  }
  if (totalMb >= 1.1) {
    return { value: 1, unit: "MB", isCustom: false };
  }
  if (totalKb >= 550) {
    return { value: 500, unit: "KB", isCustom: false };
  }
  const halfKb = Math.max(64, Math.round((totalKb * 0.5) / 10) * 10);
  return { value: halfKb, unit: "KB", isCustom: true };
}

export interface CompressController {
  isCustom: boolean;
  setIsCustom: (v: boolean) => void;
  targetValue: number;
  setTargetValue: (v: number) => void;
  targetUnit: TargetSizeUnit;
  setTargetUnit: (u: TargetSizeUnit) => void;
  targetBytes: number;
  selectFixedOption: (value: number, unit: TargetSizeUnit) => void;
  openCustom: () => void;
  allowGrayscale: boolean;
  setAllowGrayscale: (v: boolean) => void;
  saveAsCopy: boolean;
  setSaveAsCopy: (v: boolean) => void;
  audit: PdfSpaceAudit | null;
  progress: CompressProgress | null;
  running: boolean;
  cancelling: boolean;
  runCompress: (onComplete?: (msg: string) => void) => Promise<boolean>;
  cancelCompress: () => Promise<void>;
}

export function useCompressController(
  active: boolean,
  doc: DocInfo | null,
  onDocUpdated: (info: DocInfo, msg: string) => void,
  onNotify: (msg: string) => void,
  lang: Lang
): CompressController {
  const t = strings[lang];
  const [isCustom, setIsCustom] = useState(false);
  const [targetValue, setTargetValue] = useState<number>(2);
  const [targetUnit, setTargetUnit] = useState<TargetSizeUnit>("MB");
  const [allowGrayscale, setAllowGrayscale] = useState(false);
  const [saveAsCopy, setSaveAsCopy] = useState(false);
  const [audit, setAudit] = useState<PdfSpaceAudit | null>(null);
  const [progress, setProgress] = useState<CompressProgress | null>(null);
  const [running, setRunning] = useState(false);
  const [cancelling, setCancelling] = useState(false);

  const docId = doc?.doc_id ?? null;
  const docRevision = doc?.revision ?? 0;

  useEffect(() => {
    if (!active || !docId) {
      setProgress(null);
      setCancelling(false);
      return;
    }
    let alive = true;
    pdfApi
      .auditPdfSpace(docId)
      .then((res) => {
        if (!alive) return;
        setAudit(res);
        const def = defaultOptionForAudit(res);
        setTargetValue(def.value);
        setTargetUnit(def.unit);
        setIsCustom(def.isCustom);
      })
      .catch(() => {
        if (alive) setAudit(null);
      });
    return () => {
      alive = false;
    };
  }, [active, docId, docRevision]);

  useEffect(() => {
    if (!active) return;
    if (typeof window === "undefined" || !("__TAURI_INTERNALS__" in window)) {
      return;
    }
    let disposed = false;
    let unlisten: (() => Promise<void> | void) | undefined;
    const safeUnlisten = (fn: () => Promise<void> | void) => {
      try {
        void Promise.resolve(fn()).catch(() => {});
      } catch {
        // Ignore cleanup error in mocked WebView environments
      }
    };
    void listen<CompressProgress>("compress-progress", (ev) => {
      if (!disposed && ev.payload) {
        setProgress(ev.payload);
      }
    })
      .then((fn) => {
        if (disposed) {
          safeUnlisten(fn);
        } else {
          unlisten = fn;
        }
      })
      .catch(() => {});
    return () => {
      disposed = true;
      if (unlisten) {
        safeUnlisten(unlisten);
      }
    };
  }, [active]);

  const targetBytes = useMemo(() => {
    const clean = Number.isFinite(targetValue) && targetValue > 0 ? targetValue : 1;
    const mult = targetUnit === "MB" ? 1024 * 1024 : 1024;
    return Math.max(1024, Math.round(clean * mult));
  }, [targetValue, targetUnit]);

  const selectFixedOption = useCallback((value: number, unit: TargetSizeUnit) => {
    setTargetValue(value);
    setTargetUnit(unit);
    setIsCustom(false);
  }, []);

  const openCustom = useCallback(() => {
    setIsCustom(true);
  }, []);

  const cancelCompress = useCallback(async () => {
    if (!running) return;
    setCancelling(true);
    try {
      await pdfApi.cancelCompressPdf();
    } catch {
      // Ignore cancel IPC error when not running
    }
  }, [running]);

  const runCompress = useCallback(
    async (onComplete?: (msg: string) => void): Promise<boolean> => {
      if (!doc || running) return false;
      setRunning(true);
      setCancelling(false);
      setProgress(null);
      try {
        let outputPath: string | null = null;
        if (saveAsCopy) {
          const baseName = doc.file_name.replace(/\.pdf$/i, "");
          const picked = await pdfApi.pickSavePdf(`${baseName}-compressed.pdf`);
          if (!picked) {
            return false;
          }
          outputPath = picked;
        }

        const res = await pdfApi.compressPdfAdvanced(doc.doc_id, {
          mode: "target_size",
          target_bytes: targetBytes,
          allow_grayscale: allowGrayscale,
          allow_bilevel_scans: true,
          use_zopfli: true,
          strip_metadata_junk: true,
          deduplicate_streams: true,
          output_path: outputPath,
        });

        const toastMsg = formatCompressToast(res, lang);
        if (res.output_path) {
          onNotify(toastMsg);
        } else {
          onDocUpdated(res.doc_info, toastMsg);
        }
        onComplete?.(toastMsg);
        return true;
      } catch (err) {
        onNotify(t.errCompress(String(err)));
        return false;
      } finally {
        setRunning(false);
        setCancelling(false);
      }
    },
    [
      allowGrayscale,
      doc,
      lang,
      onDocUpdated,
      onNotify,
      running,
      saveAsCopy,
      t,
      targetBytes,
    ]
  );

  return {
    isCustom,
    setIsCustom,
    targetValue,
    setTargetValue,
    targetUnit,
    setTargetUnit,
    targetBytes,
    selectFixedOption,
    openCustom,
    allowGrayscale,
    setAllowGrayscale,
    saveAsCopy,
    setSaveAsCopy,
    audit,
    progress,
    running,
    cancelling,
    runCompress,
    cancelCompress,
  };
}

interface CompressPanelProps {
  lang: Lang;
  variant: "modal" | "backstage";
  ctrl: CompressController;
}

export const CompressPanel: React.FC<CompressPanelProps> = ({ lang, ctrl }) => {
  const t = strings[lang];
  const { audit, isCustom, targetBytes, progress, running, cancelling } = ctrl;

  const limitWarning = useMemo(() => {
    if (!audit) return null;
    const safeCeiling = Math.floor((targetBytes * 945) / 1000);
    if (safeCeiling >= audit.total_bytes) {
      return { tone: "ok", text: t.compressTargetAlreadyUnder };
    }
    if (safeCeiling < audit.estimated_min_bytes) {
      return {
        tone: "warn",
        text: t.compressTargetTooLowWarn(formatSizeHuman(audit.estimated_min_bytes)),
      };
    }
    return null;
  }, [audit, targetBytes, t]);

  return (
    <div className="compress-panel">
      {audit && (
        <div className="compress-size-row" data-tool="compress-audit-card">
          <span>{t.compressCurrentSizeLabel}</span>
          <strong>{formatSizeHuman(audit.total_bytes)}</strong>
        </div>
      )}

      {audit?.has_signatures && (
        <div className="compress-warn-banner" data-tool="compress-sig-warning">
          <AlertTriangle size={14} />
          <span>{t.compressSigWarning}</span>
        </div>
      )}

      <div className="compress-target-box">
        <div className="compress-section-label">{t.compressTargetLabel}</div>
        <div className="compress-option-grid">
          {FIXED_TARGET_OPTIONS.map((opt) => {
            const optBytes = opt.value * (opt.unit === "MB" ? 1024 * 1024 : 1024);
            const isSelected = !isCustom && Math.abs(targetBytes - optBytes) <= 1024;
            return (
              <button
                key={opt.label}
                type="button"
                data-tool="compress-chip"
                data-chip={opt.label}
                className={`compress-option-tile ${isSelected ? "active" : ""}`}
                disabled={running}
                onClick={() => ctrl.selectFixedOption(opt.value, opt.unit)}
              >
                {`< ${opt.label}`}
              </button>
            );
          })}
          <button
            type="button"
            data-tool="compress-chip-custom"
            className={`compress-option-tile ${isCustom ? "active" : ""}`}
            disabled={running}
            onClick={ctrl.openCustom}
          >
            {t.compressCustomOption}
          </button>
        </div>

        {isCustom && (
          <div className="compress-custom-bar" data-tool="compress-custom-bar">
            <span className="compress-custom-prefix">&lt;</span>
            <input
              type="number"
              className="input compress-custom-input"
              data-tool="compress-target-value"
              aria-label={t.compressCustomInputLabel}
              min={ctrl.targetUnit === "MB" ? 0.1 : 10}
              step={ctrl.targetUnit === "MB" ? 0.25 : 50}
              disabled={running}
              value={ctrl.targetValue}
              onChange={(e) => {
                const next = Number(e.target.value);
                ctrl.setTargetValue(Number.isFinite(next) && next > 0 ? next : 1);
              }}
            />
            <select
              className="compress-custom-unit"
              data-tool="compress-target-unit"
              disabled={running}
              value={ctrl.targetUnit}
              onChange={(e) => ctrl.setTargetUnit(e.target.value === "KB" ? "KB" : "MB")}
            >
              <option value="KB">KB</option>
              <option value="MB">MB</option>
            </select>
          </div>
        )}

        {limitWarning && (
          <div className={`compress-inline-note ${limitWarning.tone}`}>
            {limitWarning.text}
          </div>
        )}
      </div>

      <div className="compress-checks">
        <label className="compress-check-row">
          <input
            type="checkbox"
            checked={ctrl.allowGrayscale}
            disabled={running}
            onChange={(e) => ctrl.setAllowGrayscale(e.target.checked)}
          />
          <span>{t.compressOptGrayscale}</span>
        </label>

        <label className="compress-check-row">
          <input
            type="checkbox"
            checked={ctrl.saveAsCopy}
            disabled={running}
            onChange={(e) => ctrl.setSaveAsCopy(e.target.checked)}
          />
          <span>{t.compressOptSaveCopy}</span>
        </label>
      </div>

      {running && (
        <div className="compress-progress" data-tool="compress-progress">
          <div className="compress-progress-text">
            {cancelling
              ? t.compressCancelling
              : t.compressProgressSimple(progress?.percent ?? 20)}
          </div>
          <div className="compress-progress-track">
            <div
              className="compress-progress-fill"
              style={{ width: `${Math.max(8, Math.min(100, progress?.percent ?? 20))}%` }}
            />
          </div>
        </div>
      )}
    </div>
  );
};
