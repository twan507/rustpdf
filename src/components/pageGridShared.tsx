import React, { memo, useCallback, useLayoutEffect, useRef } from "react";

export interface DropTargetState {
  idx: number;
  edge: "before" | "after";
}

export interface DragGhostInfo {
  primaryLabel: string;
  primaryThumb: string | undefined;
  count: number;
  initX: number;
  initY: number;
}

export function reorderItemsByUid<T extends { uid: string }>(
  list: T[],
  draggedUids: Set<string>,
  targetIdx: number,
  edge: "before" | "after"
): T[] {
  const insertOrigIdx = edge === "after" ? targetIdx + 1 : targetIdx;
  const moving = list.filter((it) => draggedUids.has(it.uid));
  if (moving.length === 0) return list;
  let adjustedInsert = 0;
  for (let i = 0; i < insertOrigIdx && i < list.length; i++) {
    if (!draggedUids.has(list[i].uid)) adjustedInsert++;
  }
  const remaining = list.filter((it) => !draggedUids.has(it.uid));
  const clamped = Math.max(0, Math.min(remaining.length, adjustedInsert));
  const next = [...remaining.slice(0, clamped), ...moving, ...remaining.slice(clamped)];
  const unchanged = next.every((it, idx) => it.uid === list[idx]?.uid);
  return unchanged ? list : next;
}

export function computeGridDropHit(
  gridEl: HTMLElement | null,
  cx: number,
  cy: number,
  cardSelector = "[data-org-idx]",
  idxDatasetKey = "orgIdx"
): DropTargetState | null {
  if (!gridEl) return null;
  const cards = gridEl.querySelectorAll<HTMLElement>(cardSelector);
  let bestIdx: number | null = null;
  let bestEdge: "before" | "after" = "before";
  let bestDistSq = Infinity;

  for (let i = 0; i < cards.length; i++) {
    const el = cards[i];
    const r = el.getBoundingClientRect();
    const cardIdx = Number(el.dataset[idxDatasetKey]);
    if (!Number.isFinite(cardIdx)) continue;

    if (cx >= r.left && cx <= r.right && cy >= r.top && cy <= r.bottom) {
      return {
        idx: cardIdx,
        edge: cx < r.left + r.width / 2 ? "before" : "after",
      };
    }

    const clampedX = Math.max(r.left, Math.min(cx, r.right));
    const clampedY = Math.max(r.top, Math.min(cy, r.bottom));
    const dx = cx - clampedX;
    const dy = cy - clampedY;
    const distSq = dx * dx + dy * dy;
    if (distSq < bestDistSq) {
      bestDistSq = distSq;
      bestIdx = cardIdx;
      bestEdge = cx < r.left + r.width / 2 ? "before" : "after";
    }
  }

  return bestIdx !== null ? { idx: bestIdx, edge: bestEdge } : null;
}

export function stepAutoScroll(
  container: HTMLElement | null,
  pointerY: number,
  edgeZone = 56,
  maxSpeed = 14
): boolean {
  if (!container || container.scrollHeight <= container.clientHeight) return false;
  const br = container.getBoundingClientRect();
  const prevTop = container.scrollTop;
  if (pointerY < br.top + edgeZone) {
    const speed = Math.ceil(((br.top + edgeZone - pointerY) / edgeZone) * maxSpeed);
    container.scrollTop = Math.max(0, prevTop - speed);
  } else if (pointerY > br.bottom - edgeZone) {
    const speed = Math.ceil(((pointerY - (br.bottom - edgeZone)) / edgeZone) * maxSpeed);
    const maxTop = container.scrollHeight - container.clientHeight;
    container.scrollTop = Math.min(maxTop, prevTop + speed);
  }
  return container.scrollTop !== prevTop;
}

export interface PageCardShellProps {
  idx: number;
  uid: string;
  thumbUrl: string | undefined;
  hasThumbPlaceholder: boolean;
  syntheticText?: string;
  rotDelta: number;
  isSelected: boolean;
  isDragging: boolean;
  dropEdge: "before" | "after" | null;
  label: React.ReactNode;
  overlay?: React.ReactNode;
  extraClassName?: string;
  dataTool?: string;
  thumbPageAttr?: number | string;
  thumbKeyAttr?: string;
  tabIndex?: number;
  cardRef?: (el: HTMLDivElement | null) => void;
  onMouseDown?: (e: React.MouseEvent<HTMLDivElement>) => void;
  onPointerDown?: (e: React.PointerEvent<HTMLDivElement>) => void;
  onClick?: (e: React.MouseEvent<HTMLDivElement>) => void;
  onDoubleClick?: (e: React.MouseEvent<HTMLDivElement>) => void;
  onImgError?: () => void;
}

export const PageCardShell = memo<PageCardShellProps>(
  ({
    idx,
    uid,
    thumbUrl,
    hasThumbPlaceholder,
    syntheticText,
    rotDelta,
    isSelected,
    isDragging,
    dropEdge,
    label,
    overlay,
    extraClassName,
    dataTool,
    thumbPageAttr,
    thumbKeyAttr,
    tabIndex,
    cardRef,
    onMouseDown,
    onPointerDown,
    onClick,
    onDoubleClick,
    onImgError,
  }) => {
    const normRot = ((rotDelta % 4) + 4) % 4;
    const isQuarterTurn = normRot === 1 || normRot === 3;

    const className = [
      "org-card",
      extraClassName ?? "",
      isSelected ? "selected" : "",
      isDragging ? "dragging" : "",
      dropEdge === "before" ? "drop-before" : "",
      dropEdge === "after" ? "drop-after" : "",
    ]
      .filter(Boolean)
      .join(" ");

    return (
      <div
        ref={cardRef}
        data-org-idx={idx}
        data-org-uid={uid}
        data-thumb-page={thumbPageAttr}
        data-thumb-key={thumbKeyAttr}
        data-tool={dataTool}
        tabIndex={tabIndex}
        className={className}
        onMouseDown={onMouseDown}
        onPointerDown={onPointerDown}
        onClick={onClick}
        onDoubleClick={onDoubleClick}
      >
        {dropEdge && (
          <div
            className={`org-drop-line ${dropEdge}`}
            data-tool="org-drop-line"
            aria-hidden="true"
          />
        )}
        <div className="org-card-img-wrap">
          {normRot !== 0 && (
            <span className="org-card-rot-badge" data-tool="org-rot-badge">
              {normRot * 90}°
            </span>
          )}
          {overlay}
          {thumbUrl ? (
            <img
              src={thumbUrl}
              alt=""
              draggable={false}
              decoding="async"
              onError={onImgError}
              style={{
                transform: normRot
                  ? `rotate(${normRot * 90}deg)${isQuarterTurn ? " scale(0.74)" : ""}`
                  : undefined,
                transition: "transform 0.16s ease",
              }}
            />
          ) : hasThumbPlaceholder ? (
            <div className="org-card-placeholder" />
          ) : (
            <div className="org-card-synthetic">{syntheticText}</div>
          )}
        </div>
        <div className="org-card-label">{label}</div>
      </div>
    );
  }
);

export interface PageDragGhostProps extends DragGhostInfo {
  multiCaption: string;
}

export const PageDragGhost = React.forwardRef<HTMLDivElement, PageDragGhostProps>(
  ({ primaryLabel, primaryThumb, count, initX, initY, multiCaption }, ref) => {
    const innerRef = useRef<HTMLDivElement | null>(null);
    const setRefs = useCallback(
      (el: HTMLDivElement | null) => {
        innerRef.current = el;
        if (typeof ref === "function") ref(el);
        else if (ref) ref.current = el;
      },
      [ref]
    );

    useLayoutEffect(() => {
      if (innerRef.current) {
        innerRef.current.style.transform = `translate3d(${initX + 14}px, ${initY + 14}px, 0)`;
      }
    }, [initX, initY]);

    return (
      <div ref={setRefs} className="org-drag-ghost" data-tool="org-drag-ghost">
        <div className={`org-drag-ghost-card${count > 1 ? " stacked" : ""}`}>
          <div className="org-drag-ghost-thumb">
            {primaryThumb ? (
              <img src={primaryThumb} alt="" draggable={false} />
            ) : (
              <div className="org-drag-ghost-blank" />
            )}
            {count > 1 && <span className="org-drag-ghost-badge">{count}</span>}
          </div>
          <div className="org-drag-ghost-caption">
            {count > 1 ? multiCaption : primaryLabel || multiCaption}
          </div>
        </div>
      </div>
    );
  }
);
