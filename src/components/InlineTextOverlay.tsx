import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AlignCenter, AlignJustify, AlignLeft, AlignRight, GripHorizontal, Scissors } from "lucide-react";
import { strings, type Lang } from "../i18n/vi";
import type { FontFamilyInfo, NormRect, ParagraphRunInput } from "../types";
import {
  applyStyleToRange,
  remapRunsAfterTextEdit,
  runsToPlainText,
  coalesceRuns,
  styleAtOffset,
} from "../utils/richTextRuns";

function rgbaToHex(rgba: [number, number, number, number]): string {
  const [r, g, b] = rgba;
  return (
    "#" +
    [r, g, b]
      .map((v) =>
        Math.max(0, Math.min(255, Math.round(v)))
          .toString(16)
          .padStart(2, "0")
      )
      .join("")
  );
}

function hexToRgba(hex: string): [number, number, number, number] {
  const h = hex.replace("#", "");
  if (h.length !== 6) return [0, 0, 0, 255];
  return [
    parseInt(h.slice(0, 2), 16) || 0,
    parseInt(h.slice(2, 4), 16) || 0,
    parseInt(h.slice(4, 6), 16) || 0,
    255,
  ];
}

function rgbaCss(rgba: [number, number, number, number]): string {
  return `rgba(${rgba[0]}, ${rgba[1]}, ${rgba[2]}, ${(rgba[3] ?? 255) / 255})`;
}

export interface InlineTextApplyPayload {
  text: string;
  runs: ParagraphRunInput[];
  font: string;
  bold: boolean;
  italic: boolean;
  size: number;
  color: string;
  align: "left" | "center" | "right" | "justify";
  lineSpacingPt: number;
  columnWidthPt: number;
  origNormRect: NormRect;
  pushBelow: boolean;
  widthDirty: boolean;
  posDirty: boolean;
  /** Whether a line may wrap at the box width. */
  wrap: boolean;
}

type InlineResizeDir = "nw" | "n" | "ne" | "e" | "se" | "s" | "sw" | "w";

interface InlineTextOverlayProps {
  lang: Lang;
  fonts: FontFamilyInfo[];
  pageWidthPt: number;
  pageHeightPt: number;
  stageW: number;
  stageH: number;
  isNew: boolean;
  isParagraph: boolean;
  normRect: NormRect;
  columnWidthPt: number;
  angleDeg: number;
  runs: ParagraphRunInput[];
  align: "left" | "center" | "right" | "justify";
  lineSpacingPt: number;
  pushBelow: boolean;
  /** Lines belong to one running paragraph, so a longer line may wrap. */
  flows: boolean;
  onApply: (payload: InlineTextApplyPayload) => void;
  /** `charsBefore`: non-blank characters before the caret. */
  onSplitAtCursor?: (payload: InlineTextApplyPayload, charsBefore: number) => void;
  onCancel: () => void;
}

export const InlineTextOverlay: React.FC<InlineTextOverlayProps> = ({
  lang,
  fonts,
  pageWidthPt,
  pageHeightPt,
  stageW,
  stageH,
  isNew,
  isParagraph,
  normRect,
  columnWidthPt,
  angleDeg,
  runs: initialRuns,
  align: initialAlign,
  lineSpacingPt: initialLineSpacingPt,
  pushBelow: initialPushBelow,
  flows,
  onApply,
  onSplitAtCursor,
  onCancel,
}) => {
  const t = strings[lang];
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const fallbackFontRef = useRef<string>(fonts[0]?.family ?? "Arial");
  fallbackFontRef.current = fonts[0]?.family ?? "Arial";
  const activeDragCleanupRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    return () => {
      activeDragCleanupRef.current?.();
      activeDragCleanupRef.current = null;
    };
  }, []);

  const [runs, setRuns] = useState<ParagraphRunInput[]>(() =>
    initialRuns.length > 0
      ? initialRuns
      : [
          {
            text: "",
            font_family: fonts[0]?.family ?? "Arial",
            font_size: 12,
            bold: false,
            italic: false,
            fill_rgba: [0, 0, 0, 255],
          },
        ]
  );
  const [rect, setRect] = useState<NormRect>(normRect);
  const [colW, setColW] = useState<number>(Math.max(36, columnWidthPt));
  const [minHeightPx, setMinHeightPx] = useState<number | null>(null);
  const [widthDirty, setWidthDirty] = useState<boolean>(false);
  const [posDirty, setPosDirty] = useState<boolean>(false);
  const [activeResizeDim, setActiveResizeDim] = useState<string | null>(null);
  const [align, setAlign] = useState<"left" | "center" | "right" | "justify">(initialAlign);
  const [lineSpacingPt, setLineSpacingPt] = useState<number>(Math.max(8, initialLineSpacingPt));
  const [pushBelow, setPushBelow] = useState<boolean>(initialPushBelow);
  const [selRange, setSelRange] = useState<[number, number]>([0, 0]);

  useEffect(() => {
    setRuns(
      initialRuns.length > 0
        ? initialRuns
        : [
            {
              text: "",
              font_family: fallbackFontRef.current,
              font_size: 12,
              bold: false,
              italic: false,
              fill_rgba: [0, 0, 0, 255],
            },
          ]
    );
    setRect({ x: normRect.x, y: normRect.y, w: normRect.w, h: normRect.h });
    setColW(Math.max(36, columnWidthPt));
    setMinHeightPx(null);
    setWidthDirty(false);
    setPosDirty(false);
    setActiveResizeDim(null);
    setAlign(initialAlign);
    setLineSpacingPt(Math.max(8, initialLineSpacingPt));
    setPushBelow(initialPushBelow);
  }, [
    initialRuns,
    normRect.x,
    normRect.y,
    normRect.w,
    normRect.h,
    columnWidthPt,
    initialAlign,
    initialLineSpacingPt,
    initialPushBelow,
  ]);

  const wrap = isNew || flows || widthDirty;
  const plainText = useMemo(() => runsToPlainText(runs), [runs]);
  const activeStyle = useMemo(
    () => styleAtOffset(runs, selRange[1] > selRange[0] ? selRange[0] + 1 : selRange[0]),
    [runs, selRange]
  );
  const [draftSize, setDraftSize] = useState<string>(() =>
    String(Math.round(activeStyle.font_size * 10) / 10)
  );
  useEffect(() => {
    setDraftSize(String(Math.round(activeStyle.font_size * 10) / 10));
  }, [activeStyle.font_size]);

  const fontOptions = useMemo(
    () =>
      fonts.length > 0
        ? fonts
        : [{ family: "Arial", has_bold: true, has_italic: true }],
    [fonts]
  );

  const pxPerPtY = stageH / Math.max(1, pageHeightPt);
  const pxPerPtX = stageW / Math.max(1, pageWidthPt);
  const lineHeightPx = Math.max(12, lineSpacingPt * pxPerPtY);
  const primaryFontPx = Math.max(8, activeStyle.font_size * pxPerPtY);
  const boxWidthPct = (colW / Math.max(1, pageWidthPt)) * 100;
  // Without wrapping the box grows with the text, away from the side it is aligned to
  const growShift = wrap || align === "left" || align === "justify" ? 0 : align === "center" ? 50 : 100;
  const rotated = Math.abs(angleDeg) > 0.5;
  const toolbarBelow = rect.y < 0.12;
  const toolbarAlignRight = rect.x > 0.52;
  const showParaControls = !isNew && (isParagraph || plainText.includes("\n") || widthDirty);

  const syncSelection = useCallback(() => {
    const el = textareaRef.current;
    if (!el) return;
    setSelRange([el.selectionStart ?? 0, el.selectionEnd ?? 0]);
  }, []);

  const applyPatch = useCallback(
    (patch: Partial<Omit<ParagraphRunInput, "text">>, refocus = true) => {
      const [s, e] = selRange;
      setRuns((prev) => applyStyleToRange(prev, s, e, patch));
      if (refocus) {
        requestAnimationFrame(() => {
          const el = textareaRef.current;
          if (el) {
            el.focus();
            el.setSelectionRange(s, e);
          }
        });
      }
    },
    [selRange]
  );

  const buildPayload = useCallback((): InlineTextApplyPayload => {
    const first = runs[0] ?? {
      font_family: activeStyle.font_family,
      font_size: activeStyle.font_size,
      bold: activeStyle.bold,
      italic: activeStyle.italic,
      fill_rgba: activeStyle.fill_rgba,
      text: plainText,
    };
    return {
      text: plainText,
      runs,
      font: first.font_family,
      bold: first.bold,
      italic: first.italic,
      size: first.font_size,
      color: rgbaToHex(first.fill_rgba),
      align,
      lineSpacingPt,
      columnWidthPt: colW,
      origNormRect: rect,
      pushBelow,
      widthDirty,
      posDirty,
      wrap,
    };
  }, [runs, activeStyle, plainText, align, lineSpacingPt, colW, rect, pushBelow, widthDirty, posDirty, wrap]);

  const handleCommit = useCallback(() => {
    const untouched =
      !isNew &&
      !widthDirty &&
      !posDirty &&
      align === initialAlign &&
      lineSpacingPt === Math.max(8, initialLineSpacingPt) &&
      JSON.stringify(coalesceRuns(runs)) === JSON.stringify(coalesceRuns(initialRuns));
    // Nothing changed: leave the page exactly as it is
    if (untouched) onCancel();
    else onApply(buildPayload());
  }, [isNew, widthDirty, posDirty, align, initialAlign, lineSpacingPt, initialLineSpacingPt, runs, initialRuns, onCancel, onApply, buildPayload]);

  const startMoveDrag = useCallback(
    (e: React.MouseEvent) => {
      e.preventDefault();
      e.stopPropagation();
      activeDragCleanupRef.current?.();
      const startX = e.clientX;
      const startY = e.clientY;
      const origX = rect.x;
      const origY = rect.y;

      const onMove = (ev: MouseEvent) => {
        const pxDist = Math.hypot(ev.clientX - startX, ev.clientY - startY);
        if (pxDist >= 1) setPosDirty(true);
        const dx = (ev.clientX - startX) / Math.max(1, stageW);
        const dy = (ev.clientY - startY) / Math.max(1, stageH);
        setRect((prev) => ({
          ...prev,
          x: Math.max(-0.25, Math.min(1.05, origX + dx)),
          y: Math.max(-0.2, Math.min(1.05, origY + dy)),
        }));
      };
      const cleanup = () => {
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", cleanup);
        if (activeDragCleanupRef.current === cleanup) {
          activeDragCleanupRef.current = null;
        }
      };
      activeDragCleanupRef.current = cleanup;
      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseup", cleanup);
    },
    [rect.x, rect.y, stageW, stageH]
  );

  const startBoxResize = useCallback(
    (dir: InlineResizeDir, e: React.MouseEvent) => {
      e.preventDefault();
      e.stopPropagation();
      activeDragCleanupRef.current?.();
      const startX = e.clientX;
      const startY = e.clientY;
      const origX = rect.x;
      const origY = rect.y;
      const origColW = colW;
      const safePageW = Math.max(1, pageWidthPt);
      const origRightNorm = origX + origColW / safePageW;
      const origH =
        stageRef.current?.getBoundingClientRect().height ||
        Math.max(20, rect.h * Math.max(1, stageH));
      const resizeW = dir.includes("e") || dir.includes("w");
      const resizeH = dir.includes("n") || dir.includes("s");

      const onMove = (ev: MouseEvent) => {
        const dxPt = (ev.clientX - startX) / Math.max(0.05, pxPerPtX);
        const dyPx = ev.clientY - startY;
        let nextX = origX;
        let nextY = origY;
        let nextColW = origColW;
        let nextH: number | null = null;

        if (dir.includes("e")) {
          nextColW = Math.max(36, Math.min(safePageW * 1.25, origColW + dxPt));
          setWidthDirty(true);
        } else if (dir.includes("w")) {
          nextColW = Math.max(36, Math.min(safePageW * 1.25, origColW - dxPt));
          nextX = origRightNorm - nextColW / safePageW;
          setWidthDirty(true);
          setPosDirty(true);
        }

        if (dir.includes("s")) {
          nextH = Math.max(20, origH + dyPx);
        } else if (dir.includes("n")) {
          nextH = Math.max(20, origH - dyPx);
          nextY = origY + (origH - nextH) / Math.max(1, stageH);
          setPosDirty(true);
        }

        if (resizeW) {
          setColW(nextColW);
        }
        if (nextH !== null) {
          setMinHeightPx(nextH);
        }
        setRect((prev) => ({
          ...prev,
          x: nextX,
          y: nextY,
          w: resizeW ? Math.max(0.02, nextColW / safePageW) : prev.w,
          h: nextH !== null ? Math.max(0.012, nextH / Math.max(1, stageH)) : prev.h,
        }));
        setActiveResizeDim(
          resizeW && resizeH
            ? `${Math.round(nextColW)} pt · ${Math.round(nextH ?? origH)} px`
            : resizeW
              ? `${Math.round(nextColW)} pt`
              : `${Math.round(nextH ?? origH)} px`
        );
      };
      const cleanup = () => {
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", cleanup);
        setActiveResizeDim(null);
        if (activeDragCleanupRef.current === cleanup) {
          activeDragCleanupRef.current = null;
        }
      };
      activeDragCleanupRef.current = cleanup;
      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseup", cleanup);
    },
    [colW, pxPerPtX, pageWidthPt, rect.x, rect.y, rect.h, stageH]
  );

  const spacingRatio = activeStyle.font_size > 0 ? lineSpacingPt / activeStyle.font_size : 1.26;
  const closestRatio = [1.0, 1.15, 1.26, 1.5, 2.0].reduce((best, c) =>
    Math.abs(c - spacingRatio) < Math.abs(best - spacingRatio) ? c : best
  );

  return (
    <div
      className="floating-text-editor inline-on-page-editor"
      style={{
        left: `${rect.x * 100 + (rotated ? 0 : (boxWidthPct * growShift) / 100)}%`,
        top: `${rect.y * 100}%`,
        width: wrap ? `${boxWidthPct}%` : "max-content",
        minWidth: `${boxWidthPct}%`,
        transform: rotated ? `rotate(${-angleDeg}deg)` : growShift ? `translateX(-${growShift}%)` : undefined,
        transformOrigin: "top left",
      }}
      onMouseDown={(e) => e.stopPropagation()}
      onClick={(e) => e.stopPropagation()}
    >
      <div
        className={`inline-text-toolbar ${toolbarBelow ? "below" : "above"} ${
          toolbarAlignRight ? "align-right" : ""
        }`}
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div
          className="inline-drag-grip"
          title={t.dragToMoveTip}
          onMouseDown={startMoveDrag}
        >
          <GripHorizontal size={13} />
        </div>

        <select
          className="inline-tb-select"
          value={activeStyle.font_family}
          onChange={(e) => applyPatch({ font_family: e.target.value })}
        >
          {!fontOptions.some((f) => f.family === activeStyle.font_family) && (
            <option value={activeStyle.font_family}>{activeStyle.font_family}</option>
          )}
          {fontOptions.map((f) => (
            <option key={f.family} value={f.family}>
              {f.family}
            </option>
          ))}
        </select>

        <input
          type="number"
          className="input inline-tb-size"
          min={6}
          max={144}
          step={0.5}
          value={draftSize}
          onChange={(e) => {
            const raw = e.target.value;
            setDraftSize(raw);
            if (raw.trim() === "") return;
            const v = Number(raw);
            if (Number.isFinite(v) && v >= 4 && v <= 144) {
              applyPatch({ font_size: v }, false);
              setLineSpacingPt(Math.max(6, v * closestRatio));
            }
          }}
          onBlur={() => {
            setDraftSize(String(Math.round(activeStyle.font_size * 10) / 10));
          }}
        />

        {/* Bold MUST remain the first <button> inside .floating-text-editor */}
        <button
          type="button"
          className={`icon-btn ${activeStyle.bold ? "active" : ""}`}
          style={{ fontWeight: 700, borderColor: activeStyle.bold ? "var(--accent)" : undefined }}
          title={t.boldLabel}
          onClick={() => applyPatch({ bold: !activeStyle.bold })}
        >
          B
        </button>
        <button
          type="button"
          className={`icon-btn ${activeStyle.italic ? "active" : ""}`}
          style={{ fontStyle: "italic", borderColor: activeStyle.italic ? "var(--accent)" : undefined }}
          title={t.italicLabel}
          onClick={() => applyPatch({ italic: !activeStyle.italic })}
        >
          I
        </button>

        <input
          type="color"
          className="inline-tb-color"
          value={rgbaToHex(activeStyle.fill_rgba)}
          onChange={(e) => applyPatch({ fill_rgba: hexToRgba(e.target.value) })}
        />

        {showParaControls && (
          <>
            <button
              type="button"
              className={`icon-btn ${align === "left" ? "active" : ""}`}
              title={t.alignLeft}
              onClick={() => setAlign("left")}
            >
              <AlignLeft size={13} />
            </button>
            <button
              type="button"
              className={`icon-btn ${align === "center" ? "active" : ""}`}
              title={t.alignCenter}
              onClick={() => setAlign("center")}
            >
              <AlignCenter size={13} />
            </button>
            <button
              type="button"
              className={`icon-btn ${align === "right" ? "active" : ""}`}
              title={t.alignRight}
              onClick={() => setAlign("right")}
            >
              <AlignRight size={13} />
            </button>
            <button
              type="button"
              className={`icon-btn ${align === "justify" ? "active" : ""}`}
              title={t.alignJustify}
              onClick={() => setAlign("justify")}
            >
              <AlignJustify size={13} />
            </button>

            <select
              className="inline-tb-spacing"
              title={t.lineSpacingLabel}
              value={String(closestRatio)}
              onChange={(e) => {
                const factor = Number(e.target.value) || 1.26;
                setLineSpacingPt(Math.max(8, activeStyle.font_size * factor));
              }}
            >
              <option value="1">1.0x</option>
              <option value="1.15">1.15x</option>
              <option value="1.26">1.26x</option>
              <option value="1.5">1.5x</option>
              <option value="2">2.0x</option>
            </select>
          </>
        )}

        {!isNew && onSplitAtCursor && (
          <button
            type="button"
            className="icon-btn"
            data-tool="split-textbox-btn"
            title={t.splitTextBoxBtn}
            onClick={() => {
              const caret = textareaRef.current?.selectionStart ?? 0;
              const count = (s: string) => [...s.replace(/\s/g, "")].length;
              const before = count(plainText.slice(0, caret));
              if (before > 0 && before < count(plainText)) onSplitAtCursor(buildPayload(), before);
            }}
          >
            <Scissors size={13} />
          </button>
        )}

        <button type="button" className="secondary-btn inline-tb-btn" onClick={onCancel}>
          {t.cancel}
        </button>
        <button type="button" className="primary-btn inline-tb-btn" onClick={handleCommit}>
          {t.apply}
        </button>
      </div>

      <div
        ref={stageRef}
        className={`inline-text-stage ${wrap ? "" : "no-wrap"}`}
        style={{
          fontFamily: activeStyle.font_family,
          fontSize: `${primaryFontPx}px`,
          lineHeight: `${lineHeightPx}px`,
          textAlign: align,
          minHeight: minHeightPx ? `${minHeightPx}px` : undefined,
        }}
      >
        <div
          className="inline-rich-mirror"
          aria-hidden="true"
          style={{
            lineHeight: `${lineHeightPx}px`,
            textAlign: align,
          }}
        >
          {runs.map((r, idx) => (
            <span
              key={idx}
              style={{
                fontFamily: r.font_family,
                fontSize: `${Math.max(8, r.font_size * pxPerPtY)}px`,
                fontWeight: r.bold ? 700 : 400,
                fontStyle: r.italic ? "italic" : "normal",
                color: rgbaCss(r.fill_rgba),
                lineHeight: `${lineHeightPx}px`,
              }}
            >
              {r.text}
            </span>
          ))}
          {(plainText.length === 0 || plainText.endsWith("\n")) && "\u200b"}
        </div>

        <textarea
          ref={textareaRef}
          className="inline-rich-textarea"
          value={plainText}
          placeholder={isNew ? t.textPlaceholder : ""}
          style={{
            fontFamily: activeStyle.font_family,
            fontSize: `${primaryFontPx}px`,
            fontWeight: activeStyle.bold ? 700 : 400,
            fontStyle: activeStyle.italic ? "italic" : "normal",
            lineHeight: `${lineHeightPx}px`,
            textAlign: align,
          }}
          onSelect={syncSelection}
          onKeyUp={syncSelection}
          onMouseUp={syncSelection}
          onChange={(e) => {
            const nextVal = e.target.value;
            setRuns((prev) => remapRunsAfterTextEdit(prev, runsToPlainText(prev), nextVal));
            requestAnimationFrame(syncSelection);
          }}
          onKeyDown={(e) => {
            e.stopPropagation();
            if (e.key === "Escape") {
              e.preventDefault();
              onCancel();
            } else if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
              e.preventDefault();
              handleCommit();
            }
          }}
          autoFocus
        />
      </div>

      {/* A lone line never grows downward, so there is nothing below to push */}
      {showParaControls && (wrap || plainText.includes("\n")) && (
        <div className="inline-text-footer">
          <label className="inline-push-check">
            <input
              type="checkbox"
              checked={pushBelow}
              onChange={(e) => setPushBelow(e.target.checked)}
            />
            <span>{t.pushBelowLabel}</span>
          </label>
          <span className="inline-text-hint">Ctrl+Enter</span>
        </div>
      )}

      {(["top", "bottom", "left", "right"] as const).map((edge) => (
        <div
          key={edge}
          className={`inline-move-edge ${edge}`}
          data-tool={`inline-move-edge-${edge}`}
          title={t.inlineEdgeDragTip}
          onMouseDown={startMoveDrag}
        />
      ))}

      {(["nw", "n", "ne", "e", "se", "s", "sw", "w"] as const).map((dir) => (
        <div
          key={dir}
          className={`inline-resize-handle ${dir}`}
          data-inline-handle={dir}
          title={t.inlineResizeBoxTip}
          onMouseDown={(e) => startBoxResize(dir, e)}
        />
      ))}

      {activeResizeDim && <div className="inline-resize-badge">{activeResizeDim}</div>}
    </div>
  );
};
