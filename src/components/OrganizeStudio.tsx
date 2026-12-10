import React, { useEffect, useState } from "react";
import { pdfApi } from "../api/pdfApi";
import { strings, type Lang } from "../i18n/vi";
import type { DocInfo, OrganizeStep } from "../types";

interface OrganizeStudioProps {
  lang: Lang;
  doc: DocInfo;
  onClose: () => void;
  onApply: (steps: OrganizeStep[]) => Promise<void>;
  onExtractSelected: (pages: number[]) => Promise<void>;
  onNotify?: (msg: string) => void;
}

interface OrgItem {
  uid: string;
  step: OrganizeStep;
  label: string;
  thumbPageIndex: number | null;
}

export const OrganizeStudio: React.FC<OrganizeStudioProps> = ({
  lang,
  doc,
  onClose,
  onApply,
  onExtractSelected,
  onNotify,
}) => {
  const t = strings[lang];
  const [items, setItems] = useState<OrgItem[]>(() =>
    doc.pages.map((p) => ({
      uid: `p-${p.index}-${Math.random()}`,
      step: { kind: "existing_page", page_index: p.index, rotate_delta: 0 },
      label: `${t.pageWord} ${p.index + 1}`,
      thumbPageIndex: p.index,
    }))
  );
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [dragIdx, setDragIdx] = useState<number | null>(null);
  const [thumbs, setThumbs] = useState<Record<number, string>>({});
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let active = true;
    const urls: string[] = [];
    let cursor = 0;
    const workers = Array.from({ length: Math.min(4, doc.pages.length) }, async () => {
      while (active) {
        const idx = cursor++;
        if (idx >= doc.pages.length) break;
        const p = doc.pages[idx];
        try {
          const u = await pdfApi.renderThumbnailUrl(doc.doc_id, p.index, 480);
          urls.push(u);
          if (active) setThumbs((prev) => ({ ...prev, [p.index]: u }));
        } catch {}
      }
    });
    void Promise.all(workers);
    return () => {
      active = false;
      urls.forEach((u) => URL.revokeObjectURL(u));
    };
  }, [doc.doc_id, doc.revision, doc.pages]);

  const toggleSelect = (uid: string) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(uid)) next.delete(uid);
      else next.add(uid);
      return next;
    });
  };

  const rotateSelected = (delta: number) => {
    setItems((prev) =>
      prev.map((it) => {
        if (!selected.has(it.uid)) return it;
        if (it.step.kind === "existing_page" || it.step.kind === "external_pdf_page") {
          return {
            ...it,
            step: { ...it.step, rotate_delta: (it.step.rotate_delta + delta + 4) % 4 },
          };
        }
        return it;
      })
    );
  };

  const deleteSelected = () => {
    const remaining = items.filter((it) => !selected.has(it.uid));
    if (remaining.length === 0) return;
    setItems(remaining);
    setSelected(new Set());
  };

  const insertBlank = (w: number, h: number, label: string) => {
    setItems((prev) => [
      ...prev,
      {
        uid: `blank-${Date.now()}-${Math.random()}`,
        step: { kind: "blank_page", width_pt: w, height_pt: h },
        label,
        thumbPageIndex: null,
      },
    ]);
  };

  const insertExternalFiles = async () => {
    const picked = await pdfApi.pickPdfOrImageFiles();
    if (!picked) return;
    const paths = Array.isArray(picked) ? picked : [picked];
    try {
      for (const p of paths) {
        const lower = p.toLowerCase();
        if (lower.endsWith(".pdf")) {
          const ext = await pdfApi.openPdf(p);
          const newItems: OrgItem[] = ext.pages.map((ep) => ({
            uid: `ext-${ep.index}-${Math.random()}`,
            step: { kind: "external_pdf_page", path: p, page_index: ep.index, rotate_delta: 0 },
            label: `${ext.file_name} #${ep.index + 1}`,
            thumbPageIndex: null,
          }));
          await pdfApi.closeDoc(ext.doc_id);
          setItems((prev) => [...prev, ...newItems]);
        } else {
          setItems((prev) => [
            ...prev,
            {
              uid: `img-${Date.now()}-${Math.random()}`,
              step: { kind: "external_image_page", path: p, width_pt: 595.28, height_pt: 841.89 },
              label: p.split(/[\\/]/).pop() || "Image",
              thumbPageIndex: null,
            },
          ]);
        }
      }
    } catch (err) {
      onNotify?.(t.errInsertFiles(String(err)));
    }
  };

  return (
    <div className="modal-backdrop">
      <div className="modal-card wide">
        <div className="modal-head">
          <span>{t.organizeTitle(items.length)}</span>
          <button type="button" className="icon-btn" onClick={onClose}>
            {t.close}
          </button>
        </div>

        <div
          style={{
            padding: "8px 16px",
            borderBottom: "1px solid var(--border)",
            display: "flex",
            gap: 8,
            flexWrap: "wrap",
          }}
        >
          <button type="button" className="icon-btn" onClick={() => rotateSelected(-1)}>
            {t.rotateLeft90}
          </button>
          <button type="button" className="icon-btn" onClick={() => rotateSelected(1)}>
            {t.rotateRight90}
          </button>
          <button type="button" className="icon-btn" onClick={deleteSelected}>
            {t.deleteSelectedPages}
          </button>
          <button
            type="button"
            className="icon-btn"
            onClick={() => insertBlank(595.28, 841.89, t.blankA4Label)}
          >
            {t.addBlankA4}
          </button>
          <button
            type="button"
            className="icon-btn"
            onClick={() => insertBlank(841.89, 1190.55, t.blankA3Label)}
          >
            {t.addBlankA3}
          </button>
          <button type="button" className="icon-btn" onClick={insertExternalFiles}>
            {t.insertFromPdfImg}
          </button>
          <button
            type="button"
            className="icon-btn"
            disabled={selected.size === 0}
            onClick={async () => {
              const pages = items
                .filter((it) => selected.has(it.uid) && it.step.kind === "existing_page")
                .map((it) => (it.step as { kind: "existing_page"; page_index: number }).page_index);
              if (pages.length > 0) {
                try {
                  await onExtractSelected(pages);
                } catch (err) {
                  onNotify?.(t.errExtract(String(err)));
                }
              }
            }}
          >
            {t.extractSelected}
          </button>
        </div>

        <div className="modal-body">
          <div className="org-grid">
            {items.map((it, idx) => {
              const rotDelta =
                it.step.kind === "existing_page" || it.step.kind === "external_pdf_page"
                  ? it.step.rotate_delta
                  : 0;
              return (
                <div
                  key={it.uid}
                  className={`org-card ${selected.has(it.uid) ? "selected" : ""}`}
                  draggable
                  onDragStart={() => setDragIdx(idx)}
                  onDragOver={(e) => e.preventDefault()}
                  onDrop={() => {
                    if (dragIdx === null || dragIdx === idx) return;
                    setItems((prev) => {
                      const next = [...prev];
                      const [moved] = next.splice(dragIdx, 1);
                      next.splice(idx, 0, moved);
                      return next;
                    });
                    setDragIdx(null);
                  }}
                  onClick={() => toggleSelect(it.uid)}
                >
                  {it.thumbPageIndex !== null && thumbs[it.thumbPageIndex] ? (
                    <div className="org-card-img-wrap">
                      <img
                        src={thumbs[it.thumbPageIndex]}
                        alt=""
                        style={{
                          transform: rotDelta ? `rotate(${rotDelta * 90}deg)` : undefined,
                          transition: "transform 0.15s ease",
                        }}
                      />
                    </div>
                  ) : (
                    <div
                      style={{
                        height: 110,
                        width: "100%",
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "center",
                        background: "#fff",
                        color: "#444",
                        borderRadius: 4,
                        fontSize: 11,
                        padding: 6,
                        textAlign: "center",
                      }}
                    >
                      {it.label}
                    </div>
                  )}
                  <div style={{ fontSize: 11, fontWeight: 600 }}>
                    #{idx + 1} · {it.label}
                    {rotDelta !== 0 ? ` (+${rotDelta * 90}°)` : ""}
                  </div>
                </div>
              );
            })}
          </div>
        </div>

        <div className="modal-foot">
          <button type="button" className="secondary-btn" onClick={onClose}>
            {t.cancel}
          </button>
          <button
            type="button"
            className="primary-btn"
            disabled={busy}
            onClick={async () => {
              setBusy(true);
              try {
                await onApply(items.map((i) => i.step));
                onClose();
              } catch (err) {
                onNotify?.(t.errOrganize(String(err)));
              } finally {
                setBusy(false);
              }
            }}
          >
            {busy ? t.applying : t.applyChanges}
          </button>
        </div>
      </div>
    </div>
  );
};
