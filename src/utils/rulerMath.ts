import type { RulerUnit } from "../types";

export const RULER_UNITS: readonly RulerUnit[] = ["mm", "cm", "in", "pt"];

export const PT_PER_UNIT: Record<RulerUnit, number> = {
  pt: 1,
  in: 72,
  mm: 72 / 25.4,
  cm: 72 / 2.54,
};

export function nextRulerUnit(unit: RulerUnit): RulerUnit {
  const idx = RULER_UNITS.indexOf(unit);
  return RULER_UNITS[(idx + 1) % RULER_UNITS.length];
}

export interface RulerStepInfo {
  major: number;
  minor: number;
  subdivisions: number;
}

const INCH_CANDIDATES = [0.125, 0.25, 0.5, 1, 2, 5, 10, 20, 50, 100];
const METRIC_CANDIDATES = [0.1, 0.2, 0.5, 1, 2, 5, 10, 20, 25, 50, 100, 200, 500, 1000];

/** Pick major and minor tick increments so labels remain readable across zoom levels. */
export function chooseRulerStep(pxPerUnit: number, unit: RulerUnit): RulerStepInfo {
  const safePx = Math.max(0.05, pxPerUnit);
  const candidates = unit === "in" ? INCH_CANDIDATES : METRIC_CANDIDATES;
  let major = candidates[candidates.length - 1];
  for (const cand of candidates) {
    if (cand * safePx >= 56) {
      major = cand;
      break;
    }
  }

  let subdivisions = 1;
  if (unit === "in" && major <= 1) {
    subdivisions = major * safePx >= 96 ? 8 : 4;
  } else {
    const pow10 = Math.pow(10, Math.floor(Math.log10(major)));
    const mantissa = major / pow10;
    const isTwoLike = Math.abs(mantissa - 2) < 0.05 || Math.abs(mantissa - 2.5) < 0.05;
    if (isTwoLike) {
      if ((major / 5) * safePx >= 6) subdivisions = 5;
      else if ((major / 4) * safePx >= 6) subdivisions = 4;
      else if ((major / 2) * safePx >= 6) subdivisions = 2;
    } else {
      if ((major / 10) * safePx >= 6) subdivisions = 10;
      else if ((major / 5) * safePx >= 6) subdivisions = 5;
      else if ((major / 2) * safePx >= 6) subdivisions = 2;
    }
  }

  return {
    major,
    minor: major / subdivisions,
    subdivisions,
  };
}

/** Return normalized page-fraction snap steps aligned to the visible grid divisions. */
export function computeGridSnapStepNorm(
  pageWpt: number,
  pageHpt: number,
  stageW: number,
  stageH: number,
  unit: RulerUnit
): { stepNormX: number; stepNormY: number } {
  const ptPerUnit = PT_PER_UNIT[unit];
  const safeWpt = Math.max(1, pageWpt);
  const safeHpt = Math.max(1, pageHpt);
  const pxPerUnitX = (Math.max(1, stageW) / safeWpt) * ptPerUnit;
  const pxPerUnitY = (Math.max(1, stageH) / safeHpt) * ptPerUnit;

  const stepX = chooseRulerStep(pxPerUnitX, unit);
  const stepY = chooseRulerStep(pxPerUnitY, unit);

  const unitStepX = stepX.minor * pxPerUnitX >= 8 ? stepX.minor : stepX.major;
  const unitStepY = stepY.minor * pxPerUnitY >= 8 ? stepY.minor : stepY.major;

  return {
    stepNormX: (unitStepX * ptPerUnit) / safeWpt,
    stepNormY: (unitStepY * ptPerUnit) / safeHpt,
  };
}

export function formatRulerLabel(val: number, majorStep: number): string {
  const snapped = Math.round(val * 1e6) / 1e6;
  const clean = Math.abs(snapped) < 1e-6 ? 0 : snapped;
  if (majorStep >= 1) return String(Math.round(clean));
  if (majorStep >= 0.1) return clean.toFixed(1).replace(/\.0$/, "");
  return clean.toFixed(2).replace(/\.?0+$/, "");
}

export function formatGuideReadout(posNorm: number, pageDimPt: number, unit: RulerUnit): string {
  const val = (posNorm * pageDimPt) / PT_PER_UNIT[unit];
  const clean = Math.abs(val) < 1e-4 ? 0 : val;
  const digits = unit === "in" ? 2 : unit === "pt" ? 0 : 1;
  return `${clean.toFixed(digits)} ${unit}`;
}
