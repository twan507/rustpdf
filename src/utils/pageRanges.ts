/** "102–110, 115" from sorted 0-based indexes (shown 1-based). */
export function compactRanges(indexes: number[]): string {
  const parts: string[] = [];
  let i = 0;
  while (i < indexes.length) {
    let j = i;
    while (j + 1 < indexes.length && indexes[j + 1] === indexes[j] + 1) j++;
    parts.push(j > i ? `${indexes[i] + 1}–${indexes[j] + 1}` : `${indexes[i] + 1}`);
    i = j + 1;
  }
  return parts.join(", ");
}
