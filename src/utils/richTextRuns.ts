import type { ParagraphInfo, ParagraphRunInput } from "../types";

export type RunStylePatch = Partial<Omit<ParagraphRunInput, "text">>;

export function rgbaEqual(
  a: [number, number, number, number],
  b: [number, number, number, number]
): boolean {
  return a[0] === b[0] && a[1] === b[1] && a[2] === b[2] && a[3] === b[3];
}

export function runStylesEqual(a: ParagraphRunInput, b: ParagraphRunInput): boolean {
  return (
    a.font_family.toLowerCase() === b.font_family.toLowerCase() &&
    Math.abs(a.font_size - b.font_size) < 0.05 &&
    a.bold === b.bold &&
    a.italic === b.italic &&
    rgbaEqual(a.fill_rgba, b.fill_rgba)
  );
}

export function runsToPlainText(runs: ParagraphRunInput[]): string {
  return runs.map((r) => r.text).join("");
}

/**
 * Drop empty runs (keeping a single empty styled placeholder if all runs become empty)
 * and merge consecutive runs with identical styles.
 */
export function coalesceRuns(runs: ParagraphRunInput[]): ParagraphRunInput[] {
  if (runs.length === 0) return [];
  const out: ParagraphRunInput[] = [];
  for (const r of runs) {
    if (r.text.length === 0) continue;
    const prev = out[out.length - 1];
    if (prev && runStylesEqual(prev, r)) {
      prev.text += r.text;
    } else {
      out.push({
        text: r.text,
        font_family: r.font_family,
        font_size: r.font_size,
        bold: r.bold,
        italic: r.italic,
        fill_rgba: [...r.fill_rgba] as [number, number, number, number],
      });
    }
  }
  if (out.length === 0) {
    const first = runs[0];
    return [
      {
        text: "",
        font_family: first.font_family,
        font_size: first.font_size,
        bold: first.bold,
        italic: first.italic,
        fill_rgba: [...first.fill_rgba] as [number, number, number, number],
      },
    ];
  }
  return out;
}

/**
 * Convert a detected PDF ParagraphInfo into editable styled runs joined by "\n" per visual line.
 */
export function paragraphToRuns(
  para: ParagraphInfo,
  fallbackFont: string
): ParagraphRunInput[] {
  const defaultStyle: Omit<ParagraphRunInput, "text"> = {
    font_family: para.font_name || fallbackFont || "Arial",
    font_size: Math.round((para.font_size || 12) * 10) / 10,
    bold: !!para.bold,
    italic: !!para.italic,
    fill_rgba: [...(para.fill_rgba ?? [0, 0, 0, 255])] as [number, number, number, number],
  };

  if (!para.lines || para.lines.length === 0) {
    return coalesceRuns([{ ...defaultStyle, text: para.text ?? "" }]);
  }

  const out: ParagraphRunInput[] = [];
  for (let li = 0; li < para.lines.length; li++) {
    const line = para.lines[li];
    const isLast = li === para.lines.length - 1;
    if (line.runs && line.runs.length > 0) {
      for (let ri = 0; ri < line.runs.length; ri++) {
        const rr = line.runs[ri];
        const suffix = !isLast && ri === line.runs.length - 1 ? "\n" : "";
        out.push({
          text: rr.text + suffix,
          font_family: rr.font_family || defaultStyle.font_family,
          font_size: Math.round((rr.font_size || defaultStyle.font_size) * 10) / 10,
          bold: !!rr.bold,
          italic: !!rr.italic,
          fill_rgba: [...(rr.fill_rgba ?? defaultStyle.fill_rgba)] as [
            number,
            number,
            number,
            number,
          ],
        });
      }
    } else {
      out.push({
        ...defaultStyle,
        text: line.text + (isLast ? "" : "\n"),
      });
    }
  }
  return coalesceRuns(out);
}

/**
 * Extract substring slice [start, end) from runs while keeping per-character styles intact.
 */
export function sliceRunsRange(
  runs: ParagraphRunInput[],
  start: number,
  end: number
): ParagraphRunInput[] {
  if (end <= start) return [];
  const out: ParagraphRunInput[] = [];
  let pos = 0;
  for (const r of runs) {
    const rEnd = pos + r.text.length;
    if (rEnd > start && pos < end) {
      const sOff = Math.max(0, start - pos);
      const eOff = Math.min(r.text.length, end - pos);
      if (eOff > sOff) {
        out.push({
          text: r.text.slice(sOff, eOff),
          font_family: r.font_family,
          font_size: r.font_size,
          bold: r.bold,
          italic: r.italic,
          fill_rgba: [...r.fill_rgba] as [number, number, number, number],
        });
      }
    }
    pos = rEnd;
    if (pos >= end) break;
  }
  return out;
}

/**
 * Look up run style immediately preceding or at `offset`.
 */
export function styleAtOffset(
  runs: ParagraphRunInput[],
  offset: number
): Omit<ParagraphRunInput, "text"> {
  if (runs.length === 0) {
    return {
      font_family: "Arial",
      font_size: 12,
      bold: false,
      italic: false,
      fill_rgba: [0, 0, 0, 255],
    };
  }
  const target = Math.max(0, offset - 1);
  let pos = 0;
  for (const r of runs) {
    const rEnd = pos + r.text.length;
    if (target < rEnd || r === runs[runs.length - 1]) {
      return {
        font_family: r.font_family,
        font_size: r.font_size,
        bold: r.bold,
        italic: r.italic,
        fill_rgba: [...r.fill_rgba] as [number, number, number, number],
      };
    }
    pos = rEnd;
  }
  const first = runs[0];
  return {
    font_family: first.font_family,
    font_size: first.font_size,
    bold: first.bold,
    italic: first.italic,
    fill_rgba: [...first.fill_rgba] as [number, number, number, number],
  };
}

/**
 * Remap per-run formatting after a textarea value edit using minimal common prefix + suffix diff.
 */
export function remapRunsAfterTextEdit(
  oldRuns: ParagraphRunInput[],
  oldText: string,
  newText: string,
  activeStyle?: RunStylePatch
): ParagraphRunInput[] {
  const minLen = Math.min(oldText.length, newText.length);
  let prefix = 0;
  while (prefix < minLen && oldText.charCodeAt(prefix) === newText.charCodeAt(prefix)) {
    prefix++;
  }
  let suffix = 0;
  while (
    prefix + suffix < minLen &&
    oldText.charCodeAt(oldText.length - 1 - suffix) ===
      newText.charCodeAt(newText.length - 1 - suffix)
  ) {
    suffix++;
  }

  const baseStyle = {
    ...styleAtOffset(oldRuns, prefix),
    ...(activeStyle ?? {}),
  };

  if (newText.length === 0) {
    return [{ ...baseStyle, text: "" }];
  }

  const prefixRuns = sliceRunsRange(oldRuns, 0, prefix);
  const insertedText = newText.slice(prefix, newText.length - suffix);
  const suffixRuns = sliceRunsRange(oldRuns, oldText.length - suffix, oldText.length);

  const combined: ParagraphRunInput[] = [...prefixRuns];
  if (insertedText.length > 0) {
    combined.push({
      ...baseStyle,
      text: insertedText,
    });
  }
  combined.push(...suffixRuns);
  return coalesceRuns(combined);
}

/**
 * Apply style patch to [selStart, selEnd). When selection is collapsed (selStart === selEnd),
 * applies the style change across the entire run array.
 */
export function applyStyleToRange(
  runs: ParagraphRunInput[],
  selStart: number,
  selEnd: number,
  patch: RunStylePatch
): ParagraphRunInput[] {
  const totalLen = runsToPlainText(runs).length;
  const s = Math.max(0, Math.min(totalLen, selStart));
  const e = Math.max(0, Math.min(totalLen, selEnd));

  if (s >= e) {
    return coalesceRuns(
      runs.map((r) => ({
        ...r,
        ...patch,
        fill_rgba: patch.fill_rgba
          ? ([...patch.fill_rgba] as [number, number, number, number])
          : r.fill_rgba,
      }))
    );
  }

  const before = sliceRunsRange(runs, 0, s);
  const mid = sliceRunsRange(runs, s, e).map((r) => ({
    ...r,
    ...patch,
    fill_rgba: patch.fill_rgba
      ? ([...patch.fill_rgba] as [number, number, number, number])
      : r.fill_rgba,
  }));
  const after = sliceRunsRange(runs, e, totalLen);
  return coalesceRuns([...before, ...mid, ...after]);
}

/**
 * Split runs cleanly at caret offset for Split Text Box action.
 */
export function splitRunsAtOffset(
  runs: ParagraphRunInput[],
  offset: number
): [ParagraphRunInput[], ParagraphRunInput[]] {
  const total = runsToPlainText(runs).length;
  const splitAt = Math.max(0, Math.min(total, offset));
  let before = coalesceRuns(sliceRunsRange(runs, 0, splitAt));
  let after = coalesceRuns(sliceRunsRange(runs, splitAt, total));

  // Strip one boundary newline cleanly so split boxes don't inherit a leading/trailing blank line
  const beforeLast = before[before.length - 1];
  if (beforeLast && beforeLast.text.endsWith("\n")) {
    beforeLast.text = beforeLast.text.slice(0, -1);
    before = coalesceRuns(before);
  }
  const afterFirst = after[0];
  if (afterFirst && afterFirst.text.startsWith("\n")) {
    afterFirst.text = afterFirst.text.slice(1);
    after = coalesceRuns(after);
  }
  return [before, after];
}
