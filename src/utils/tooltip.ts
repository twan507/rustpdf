/** Delay before showing a tooltip once the pointer rests on an element. */
export const TOOLTIP_DELAY_MS = 700;
/** Pointer jitter within this distance (px) still counts as resting. */
export const TOOLTIP_STILL_PX = 3;

const TOOLTIP_GAP_PX = 6;
const TOOLTIP_MARGIN_PX = 8;

interface RectBox {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

function captureRect(el: Element): RectBox | null {
  const r = el.getBoundingClientRect();
  if (r.width === 0 && r.height === 0) return null;
  return { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
}

function pointInRect(x: number, y: number, r: RectBox): boolean {
  return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
}

function isInertElement(el: Element | null): boolean {
  let cur: Element | null = el;
  while (cur) {
    if (cur.hasAttribute("inert") || (cur as HTMLElement).inert === true) {
      return true;
    }
    cur = cur.parentElement;
  }
  return false;
}

function getHitElement(
  clientX: number,
  clientY: number,
  fallback: EventTarget | null
): Element | null {
  if (Number.isFinite(clientX) && Number.isFinite(clientY)) {
    const hit = document.elementFromPoint(clientX, clientY);
    if (hit) return hit;
  }
  if (fallback instanceof Element) return fallback;
  if (fallback instanceof Node) return fallback.parentElement;
  return null;
}

/**
 * Installs a single unified tooltip layer that reads native `title` attributes
 * across the entire app, shows after the pointer rests for TOOLTIP_DELAY_MS,
 * supports disabled controls via hit-testing, and temporarily suppresses `title`
 * along the hovered ancestor chain without losing React updates.
 *
 * Returns a cleanup function that restores all suppressed `title` attributes,
 * detaches all listeners/observers, and removes the tooltip element.
 */
export function initUnifiedTooltips(): () => void {
  if (typeof document === "undefined" || !document.body) {
    return () => {};
  }

  const tooltipEl = document.createElement("div");
  tooltipEl.className = "app-tooltip";
  tooltipEl.setAttribute("role", "tooltip");
  tooltipEl.setAttribute("aria-hidden", "true");
  document.body.appendChild(tooltipEl);

  let activeTarget: Element | null = null;
  let suppressedTarget: Element | null = null;
  let suppressedRect: RectBox | null = null;
  let showTimer: number | null = null;
  let isVisible = false;
  let restX = 0;
  let restY = 0;
  let lastClientX = -1;
  let lastClientY = -1;

  // Map of elements whose native `title` is temporarily replaced with "" while hovered,
  // storing their real title string so we can restore it on leave (or keep React's latest).
  const suppressedTitles = new Map<Element, string>();
  const observedAncestors = new Set<Element>();
  let removalObserving = false;

  const clearShowTimer = (): void => {
    if (showTimer !== null) {
      window.clearTimeout(showTimer);
      showTimer = null;
    }
  };

  const hideTooltipVisual = (): void => {
    isVisible = false;
    tooltipEl.classList.remove("visible");
    tooltipEl.setAttribute("aria-hidden", "true");
    tooltipEl.textContent = "";
  };

  const getEffectiveTitle = (el: Element): string | null => {
    if (suppressedTitles.has(el)) {
      return suppressedTitles.get(el)!;
    }
    if (el.hasAttribute("title")) {
      return el.getAttribute("title");
    }
    return null;
  };

  const handleAttrMutations = (records: MutationRecord[]): void => {
    if (records.length === 0) return;

    const toReSuppress: Element[] = [];
    const seenTitleTargets = new Set<Element>();
    let activeTitleChanged = false;
    let inertTriggered = false;

    for (const rec of records) {
      if (!(rec.target instanceof Element)) continue;
      const el = rec.target;

      if (rec.attributeName === "inert") {
        if (activeTarget && isInertElement(activeTarget)) {
          inertTriggered = true;
        }
        continue;
      }

      if (rec.attributeName !== "title") continue;
      if (seenTitleTargets.has(el)) continue;
      seenTitleTargets.add(el);

      if (suppressedTitles.has(el)) {
        if (!el.hasAttribute("title")) {
          // React removed `title` (e.g. title={undefined}): do not restore stale value.
          suppressedTitles.delete(el);
          if (el === activeTarget) activeTitleChanged = true;
        } else {
          const nextVal = el.getAttribute("title") ?? "";
          if (nextVal.length === 0) {
            // React explicitly set `title=""`.
            suppressedTitles.delete(el);
            if (el === activeTarget) activeTitleChanged = true;
          } else {
            // React updated `title` to a new value (e.g. language or state change).
            suppressedTitles.set(el, nextVal);
            toReSuppress.push(el);
            if (el === activeTarget) activeTitleChanged = true;
          }
        }
      } else if (observedAncestors.has(el) && el.hasAttribute("title")) {
        const nextVal = el.getAttribute("title") ?? "";
        if (nextVal.length > 0) {
          suppressedTitles.set(el, nextVal);
          toReSuppress.push(el);
        }
      }
    }

    if (toReSuppress.length > 0) {
      for (const el of toReSuppress) {
        if (el.isConnected) {
          el.setAttribute("title", "");
        }
      }
      attrObserver.takeRecords();
    }

    if (inertTriggered) {
      resetAll();
      return;
    }

    if (activeTitleChanged && activeTarget) {
      const nextText = getEffectiveTitle(activeTarget);
      if (!nextText || !nextText.trim()) {
        hideTooltipVisual();
        clearShowTimer();
      } else if (isVisible) {
        positionAndShow(activeTarget);
      }
    }
  };

  const attrObserver = new MutationObserver(handleAttrMutations);

  const flushAttrMutations = (): void => {
    const pending = attrObserver.takeRecords();
    if (pending.length > 0) {
      handleAttrMutations(pending);
    }
  };

  const removalObserver = new MutationObserver(() => {
    if (activeTarget && !activeTarget.isConnected) {
      const keepRect = suppressedTarget === activeTarget ? suppressedRect : null;
      resetAll();
      suppressedRect = keepRect;
      return;
    }
    for (const [el, saved] of suppressedTitles) {
      if (!el.isConnected) {
        el.setAttribute("title", saved);
        suppressedTitles.delete(el);
      }
    }
    if (suppressedTarget && !suppressedTarget.isConnected) {
      suppressedTarget = null;
    }
    if (suppressedTitles.size === 0 && !activeTarget && !suppressedTarget) {
      syncObservers([]);
    }
  });

  const syncObservers = (ancestors: Element[]): void => {
    const needAttrTargets =
      suppressedTitles.size > 0 || activeTarget !== null ? ancestors : [];
    let changed = needAttrTargets.length !== observedAncestors.size;
    if (!changed) {
      for (const el of needAttrTargets) {
        if (!observedAncestors.has(el)) {
          changed = true;
          break;
        }
      }
    }
    if (changed) {
      attrObserver.disconnect();
      observedAncestors.clear();
      for (const el of needAttrTargets) {
        attrObserver.observe(el, {
          attributes: true,
          attributeFilter: ["title", "inert"],
        });
        observedAncestors.add(el);
      }
    }

    const needRemoval =
      suppressedTitles.size > 0 ||
      activeTarget !== null ||
      suppressedTarget !== null;
    if (needRemoval && !removalObserving && document.body) {
      removalObserver.observe(document.body, { childList: true, subtree: true });
      removalObserving = true;
    } else if (!needRemoval && removalObserving) {
      removalObserver.disconnect();
      removalObserving = false;
    }
  };

  const applySuppressedChain = (
    suppressMap: Map<Element, string>,
    ancestors: Element[]
  ): void => {
    let mutated = false;

    for (const [el, saved] of suppressedTitles) {
      if (!suppressMap.has(el)) {
        el.setAttribute("title", saved);
        suppressedTitles.delete(el);
        mutated = true;
      }
    }

    for (const [el, text] of suppressMap) {
      if (!suppressedTitles.has(el)) {
        suppressedTitles.set(el, text);
        el.setAttribute("title", "");
        mutated = true;
      }
    }

    if (mutated) {
      attrObserver.takeRecords();
    }

    syncObservers(ancestors);
  };

  const restoreAllTitles = (): void => {
    if (suppressedTitles.size === 0) {
      syncObservers([]);
      return;
    }
    for (const [el, saved] of suppressedTitles) {
      el.setAttribute("title", saved);
    }
    suppressedTitles.clear();
    attrObserver.takeRecords();
    syncObservers([]);
  };

  const resetAll = (): void => {
    flushAttrMutations();
    clearShowTimer();
    hideTooltipVisual();
    activeTarget = null;
    suppressedTarget = null;
    suppressedRect = null;
    restoreAllTitles();
  };

  const resolveHover = (
    hitEl: Element | null
  ): {
    target: Element | null;
    suppressMap: Map<Element, string>;
    ancestors: Element[];
  } => {
    const suppressMap = new Map<Element, string>();
    const ancestors: Element[] = [];
    if (!hitEl || !hitEl.isConnected || isInertElement(hitEl)) {
      return { target: null, suppressMap, ancestors };
    }

    let target: Element | null = null;
    let stoppedTitleSearch = false;
    let cur: Element | null = hitEl;

    while (cur && cur !== document.documentElement) {
      ancestors.push(cur);
      if (cur !== document.body) {
        const effective = getEffectiveTitle(cur);
        if (effective !== null) {
          if (!stoppedTitleSearch) {
            if (effective.trim().length > 0) {
              target = cur;
            }
            stoppedTitleSearch = true;
          }
          if (effective.length > 0) {
            suppressMap.set(cur, effective);
          }
        }
      }
      cur = cur.parentElement;
    }

    return { target, suppressMap, ancestors };
  };

  const positionAndShow = (target: Element): void => {
    flushAttrMutations();
    if (
      activeTarget !== target ||
      !target.isConnected ||
      isInertElement(target)
    ) {
      hideTooltipVisual();
      return;
    }

    const raw = getEffectiveTitle(target);
    if (!raw || !raw.trim()) {
      hideTooltipVisual();
      return;
    }

    if (lastClientX >= 0 && lastClientY >= 0) {
      const hitNow = document.elementFromPoint(lastClientX, lastClientY);
      if (hitNow && hitNow !== target && !target.contains(hitNow)) {
        resetAll();
        return;
      }
    }

    const rect = target.getBoundingClientRect();
    if (rect.width === 0 && rect.height === 0) {
      hideTooltipVisual();
      return;
    }

    tooltipEl.textContent = raw.trim();
    tooltipEl.style.left = "0px";
    tooltipEl.style.top = "0px";

    const tipRect = tooltipEl.getBoundingClientRect();
    const tw = Math.ceil(tipRect.width);
    const th = Math.ceil(tipRect.height);
    const vw = window.innerWidth;
    const vh = window.innerHeight;

    const spaceBelow = vh - TOOLTIP_MARGIN_PX - (rect.bottom + TOOLTIP_GAP_PX);
    const spaceAbove = rect.top - TOOLTIP_GAP_PX - TOOLTIP_MARGIN_PX;

    let placement: "bottom" | "top" = "bottom";
    if (th > spaceBelow && (spaceAbove >= th || spaceAbove > spaceBelow)) {
      placement = "top";
    }

    const rawLeft = rect.left + rect.width / 2 - tw / 2;
    const left = Math.max(
      TOOLTIP_MARGIN_PX,
      Math.min(vw - TOOLTIP_MARGIN_PX - tw, rawLeft)
    );
    const rawTop =
      placement === "bottom"
        ? rect.bottom + TOOLTIP_GAP_PX
        : rect.top - TOOLTIP_GAP_PX - th;
    const top = Math.max(
      TOOLTIP_MARGIN_PX,
      Math.min(vh - TOOLTIP_MARGIN_PX - th, rawTop)
    );

    tooltipEl.style.left = `${Math.round(left)}px`;
    tooltipEl.style.top = `${Math.round(top)}px`;
    tooltipEl.setAttribute("data-placement", placement);
    tooltipEl.setAttribute("aria-hidden", "false");
    tooltipEl.classList.add("visible");
    isVisible = true;
  };

  const isPointInSuppressedRect = (x: number, y: number): boolean =>
    suppressedRect !== null && Number.isFinite(x) && Number.isFinite(y) && pointInRect(x, y, suppressedRect);

  const scheduleShow = (target: Element, x: number, y: number): void => {
    clearShowTimer();
    restX = x;
    restY = y;
    showTimer = window.setTimeout(() => {
      showTimer = null;
      const suppressed =
        suppressedTarget === target ||
        (suppressedTarget === null && isPointInSuppressedRect(lastClientX, lastClientY));
      if (activeTarget === target && !suppressed) {
        positionAndShow(target);
      }
    }, TOOLTIP_DELAY_MS);
  };

  const handlePointerAt = (
    clientX: number,
    clientY: number,
    eventTarget: EventTarget | null,
    buttons: number
  ): void => {
    flushAttrMutations();
    lastClientX = clientX;
    lastClientY = clientY;

    if (buttons !== 0) {
      // Dragging: no hit test here, it would force a layout on every frame of a canvas drag
      onInterrupt();
      return;
    }

    const hitEl = getHitElement(clientX, clientY, eventTarget);
    const { target: nextTarget, suppressMap, ancestors } = resolveHover(hitEl);

    if (suppressedTarget && suppressedTarget.isConnected) {
      if (nextTarget !== suppressedTarget) {
        suppressedTarget = null;
        suppressedRect = null;
      }
    } else {
      suppressedTarget = null;
      if (suppressedRect && !pointInRect(clientX, clientY, suppressedRect)) {
        suppressedRect = null;
      }
    }

    const isSuppressed =
      (suppressedTarget !== null && nextTarget === suppressedTarget) ||
      (suppressedTarget === null && isPointInSuppressedRect(clientX, clientY));

    if (!nextTarget) {
      hideTooltipVisual();
      clearShowTimer();
      activeTarget = null;
      applySuppressedChain(suppressMap, ancestors);
      return;
    }

    if (nextTarget === activeTarget) {
      applySuppressedChain(suppressMap, ancestors);
      if (isSuppressed || isVisible) {
        return;
      }
      if (showTimer !== null) {
        if (
          Math.abs(clientX - restX) > TOOLTIP_STILL_PX ||
          Math.abs(clientY - restY) > TOOLTIP_STILL_PX
        ) {
          scheduleShow(activeTarget, clientX, clientY);
        }
      }
      return;
    }

    hideTooltipVisual();
    clearShowTimer();
    activeTarget = nextTarget;
    applySuppressedChain(suppressMap, ancestors);
    if (isSuppressed) {
      return;
    }
    scheduleShow(activeTarget, clientX, clientY);
  };

  const onPointerMove = (e: PointerEvent): void => {
    if (e.pointerType === "touch") return;
    handlePointerAt(e.clientX, e.clientY, e.target, e.buttons);
  };

  const onPointerOver = (e: PointerEvent): void => {
    if (e.pointerType === "touch") return;
    handlePointerAt(e.clientX, e.clientY, e.target, e.buttons);
  };

  const onPointerOut = (e: PointerEvent): void => {
    if (e.pointerType === "touch") return;
    if (e.relatedTarget === null) {
      const outsideViewport =
        e.clientX <= 0 ||
        e.clientY <= 0 ||
        e.clientX >= window.innerWidth ||
        e.clientY >= window.innerHeight;
      if (outsideViewport || !document.elementFromPoint(e.clientX, e.clientY)) {
        resetAll();
      }
    }
  };

  const onPointerLeaveDoc = (): void => {
    resetAll();
  };

  const onPointerDown = (e: PointerEvent): void => {
    flushAttrMutations();
    hideTooltipVisual();
    clearShowTimer();
    const hitEl = getHitElement(e.clientX, e.clientY, e.target);
    const { target, suppressMap, ancestors } = resolveHover(hitEl);
    if (target) {
      activeTarget = target;
      suppressedTarget = target;
      suppressedRect = captureRect(target);
      applySuppressedChain(suppressMap, ancestors);
    } else {
      activeTarget = null;
      suppressedTarget = null;
      suppressedRect = null;
      applySuppressedChain(suppressMap, ancestors);
    }
  };

  const onInterrupt = (): void => {
    hideTooltipVisual();
    clearShowTimer();
    if (activeTarget) {
      suppressedTarget = activeTarget;
      suppressedRect = captureRect(activeTarget);
    }
  };

  const onScroll = (): void => {
    if (activeTarget && lastClientX >= 0 && lastClientY >= 0) {
      const hitNow = document.elementFromPoint(lastClientX, lastClientY);
      if (!hitNow || (hitNow !== activeTarget && !activeTarget.contains(hitNow))) {
        resetAll();
        return;
      }
    }
    onInterrupt();
  };

  const onWindowBlur = (): void => {
    resetAll();
  };

  const onVisibilityChange = (): void => {
    if (document.hidden) {
      resetAll();
    }
  };

  document.addEventListener("pointermove", onPointerMove, { capture: true, passive: true });
  document.addEventListener("pointerover", onPointerOver, { capture: true, passive: true });
  document.addEventListener("pointerout", onPointerOut, { capture: true, passive: true });
  document.documentElement.addEventListener("pointerleave", onPointerLeaveDoc);
  document.addEventListener("pointerdown", onPointerDown, true);
  document.addEventListener("wheel", onInterrupt, { capture: true, passive: true });
  document.addEventListener("scroll", onScroll, { capture: true, passive: true });
  document.addEventListener("keydown", onInterrupt, true);
  document.addEventListener("dragstart", onInterrupt, true);
  window.addEventListener("blur", onWindowBlur);
  window.addEventListener("resize", onInterrupt);
  document.addEventListener("visibilitychange", onVisibilityChange);

  return () => {
    document.removeEventListener("pointermove", onPointerMove, { capture: true });
    document.removeEventListener("pointerover", onPointerOver, { capture: true });
    document.removeEventListener("pointerout", onPointerOut, { capture: true });
    document.documentElement.removeEventListener("pointerleave", onPointerLeaveDoc);
    document.removeEventListener("pointerdown", onPointerDown, true);
    document.removeEventListener("wheel", onInterrupt, { capture: true });
    document.removeEventListener("scroll", onScroll, { capture: true });
    document.removeEventListener("keydown", onInterrupt, true);
    document.removeEventListener("dragstart", onInterrupt, true);
    window.removeEventListener("blur", onWindowBlur);
    window.removeEventListener("resize", onInterrupt);
    document.removeEventListener("visibilitychange", onVisibilityChange);
    resetAll();
    attrObserver.disconnect();
    removalObserver.disconnect();
    tooltipEl.remove();
  };
}
