import React, { useLayoutEffect, useRef } from "react";

/** Tools that belong together, set apart by a thin rule. The name is for screen readers. */
export const RibbonGroup: React.FC<{ label: string; children: React.ReactNode }> = ({
  label,
  children,
}) => (
  <div className="ribbon-group" role="group" aria-label={label}>
    {children}
  </div>
);

const STEPS = ["", "fit-stacks", "fit-stacks fit-all"];

/** Buttons that lost their text say it in a tooltip instead. */
function nameIconButtons(bar: HTMLElement) {
  for (const btn of bar.querySelectorAll<HTMLElement>(".tool-btn")) {
    const auto = btn.dataset.autoTitle !== undefined;
    if (btn.hasAttribute("title") && !auto) continue;
    const text = btn.querySelector("span");
    if (text && text.offsetWidth <= 1) {
      btn.dataset.autoTitle = "";
      btn.title = text.textContent ?? "";
    } else if (auto) {
      delete btn.dataset.autoTitle;
      btn.removeAttribute("title");
    }
  }
}

/** Row of ribbon tools that drops button text in steps until every button is in view. */
export const RibbonBar: React.FC<{ children: React.ReactNode }> = ({ children }) => {
  const barRef = useRef<HTMLDivElement | null>(null);
  const fittedRef = useRef("");

  const fit = () => {
    const bar = barRef.current;
    if (!bar) return;
    const content = [...bar.querySelectorAll(".tool-btn > span")].map((s) => s.textContent).join("|");
    const state = `${bar.clientWidth} ${content}`;
    if (state === fittedRef.current) return;
    fittedRef.current = state;
    for (const step of STEPS) {
      bar.className = `ribbon-bar ${step}`.trim();
      if (bar.scrollWidth <= bar.clientWidth) break;
    }
    nameIconButtons(bar);
  };

  // Every render: the tab, the language or the set of buttons may have changed.
  useLayoutEffect(fit);
  useLayoutEffect(() => {
    if (!barRef.current || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(fit);
    ro.observe(barRef.current);
    return () => ro.disconnect();
  }, []);

  return (
    <div ref={barRef} className="ribbon-bar">
      {children}
    </div>
  );
};
