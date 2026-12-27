const byName = new Intl.Collator(["vi", "en"], { numeric: true, sensitivity: "base" });

export function fileNameOf(path: string): string {
  return path.split(/[\\/]/).pop() || path;
}

export function compareFileNames(a: string, b: string): number {
  return byName.compare(a, b);
}

/**
 * Windows hands back a multi-file pick or drop starting from the file clicked last, so files taken
 * together are put in name order, with 2 before 10.
 */
export function sortPathsByName(paths: string[]): string[] {
  return [...paths].sort((a, b) => byName.compare(fileNameOf(a), fileNameOf(b)) || byName.compare(a, b));
}

/** Moves the chosen entries one place up or down, keeping their own order. */
export function moveChosenByOne<T extends { uid: string }>(
  list: T[],
  chosen: Set<string>,
  dir: -1 | 1
): T[] {
  const next = [...list];
  const order = dir < 0 ? next.map((_, i) => i) : next.map((_, i) => next.length - 1 - i);
  let changed = false;
  for (const i of order) {
    const j = i + dir;
    if (!chosen.has(next[i].uid) || j < 0 || j >= next.length || chosen.has(next[j].uid)) continue;
    [next[i], next[j]] = [next[j], next[i]];
    changed = true;
  }
  return changed ? next : list;
}
