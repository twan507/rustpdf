import React, { useState } from "react";
import { Scissors } from "lucide-react";
import type { PageTextMap, ParagraphInfo } from "../types";
import { findTextCut, type TextCut } from "../utils/textCuts";

const pct = (v: number) => `${v * 100}%`;

/** "Split Text" mode: a cut line follows the pointer over the text blocks, one click splits there. */
export const TextCutLayer: React.FC<{
  paragraphs: ParagraphInfo[];
  textMap: PageTextMap | null;
  tip: string;
  onCut: (para: ParagraphInfo, charsBefore: number) => void;
}> = ({ paragraphs, textMap, tip, onCut }) => {
  const [hover, setHover] = useState<{ paraId: number; x: number; y: number; cut: TextCut } | null>(null);

  const locate = (para: ParagraphInfo, e: React.MouseEvent) => {
    const page = e.currentTarget.parentElement?.getBoundingClientRect();
    if (!page) return null;
    const x = (e.clientX - page.left) / page.width;
    const y = (e.clientY - page.top) / page.height;
    const cut = findTextCut(para, textMap, x, y);
    return cut && { paraId: para.id, x, y, cut };
  };

  const cut = hover?.cut;
  return (
    <>
      {paragraphs.map((para) => {
        const r = para.norm_rect;
        return (
          <div
            key={para.id}
            className={`text-cut-block ${hover?.paraId === para.id ? "is-hovered" : ""}`}
            data-tool="text-cut-block"
            style={{ left: pct(r.x), top: pct(r.y), width: pct(r.w), height: pct(r.h) }}
            title={tip}
            onMouseDown={(e) => e.stopPropagation()}
            onMouseMove={(e) => setHover(locate(para, e))}
            onMouseLeave={() => setHover(null)}
            onClick={(e) => {
              e.stopPropagation();
              const at = locate(para, e);
              setHover(null);
              if (at) onCut(para, at.cut.charsBefore);
            }}
          />
        );
      })}
      {hover && cut && (
        <div
          className={`text-cut-guide ${cut.kind}`}
          data-tool="text-cut-guide"
          data-chars-before={cut.charsBefore}
          style={
            cut.kind === "line"
              ? { top: pct(cut.at), left: pct(cut.from), width: pct(cut.to - cut.from) }
              : { left: pct(cut.at), top: pct(cut.from), height: pct(cut.to - cut.from) }
          }
        >
          <Scissors
            size={12}
            style={cut.kind === "line" ? { left: pct((hover.x - cut.from) / Math.max(1e-6, cut.to - cut.from)) } : undefined}
          />
        </div>
      )}
    </>
  );
};
