import test from "node:test";
import assert from "node:assert/strict";
import {
  buildTextSelection,
  findNearestCharIndex,
  findParagraphBoundsAt,
  findWordBoundsAt,
} from "../src/utils/pdfTextCopy.ts";

function makeLineMap(lines, opts = {}) {
  const aspect = opts.aspect ?? 841.89 / 595.28;
  const cw = opts.cw ?? 7.0 / 595.28;
  const ch = opts.ch ?? 12.0 / 841.89;
  const x0 = opts.x0 ?? 0.10;
  const y0 = opts.y0 ?? 0.20;
  const step = opts.step ?? ch * 1.25;
  let text = "";
  const rects = [];
  const angles = [];
  for (let li = 0; li < lines.length; li++) {
    const ln = lines[li];
    const y = y0 + li * step;
    let x = x0;
    for (const chStr of Array.from(ln)) {
      text += chStr;
      if (chStr === " ") {
        rects.push([x, y, cw, ch]);
        angles.push(opts.spaceAngle ?? -1);
      } else {
        rects.push([x, y, cw, ch]);
        angles.push(opts.angle ?? 0);
      }
      x += cw;
    }
    if (li + 1 < lines.length) {
      text += "\r\n";
      rects.push([0, 0, 0, 0], [0, 0, 0, 0]);
      angles.push(-1, -1);
    }
  }
  return { tm: { text, rects, angles }, aspect };
}

test("A.5: rotated 90/270 vertical line space with missing angle inherits line direction and does not steal drag selection", () => {
  // Two parallel 270° CW (90° CCW, reading bottom-to-top) vertical lines (12 pt on A4):
  // Line 1 at x = 0.200..0.220: "word1" (bottom) + wide geometric word gap + "word2" (top), NO space glyph box in gap
  // Line 2 at x = 0.232..0.252 (dx = 0.012 from line 1): "abcde fghij" WITH a real boxed ' ' right at the cursor's ny!
  // Space in Line 2 has angle = -1 (or angles omitted) — must inherit Line 2's vertical orientation.
  const lineW = 12.0 / 595.28; // ~0.0202 visual thickness along X
  const glyphH = 7.0 / 841.89; // ~0.0083 advance along Y
  const buildVerticalUp = (x, parts, includeSpaceBox, spaceAngle) => {
    let text = "";
    const rects = [];
    const angles = [];
    let y = 0.700;
    for (let pi = 0; pi < parts.length; pi++) {
      for (const c of parts[pi]) {
        y -= glyphH;
        text += c;
        rects.push([x, y, lineW, glyphH]);
        angles.push(270);
      }
      if (pi + 1 < parts.length) {
        // 3.6 * glyphH (~0.030) vertical gap between words
        if (includeSpaceBox) {
          text += " ";
          rects.push([x, y - glyphH * 2.3, lineW, glyphH]);
          angles.push(spaceAngle);
        }
        y -= glyphH * 3.6;
      }
    }
    return { text, rects, angles };
  };

  const l1 = buildVerticalUp(0.200, ["word1", "word2"], false, -1);
  const l2 = buildVerticalUp(0.200 + lineW + 0.012, ["abcde", "fghij"], true, -1);

  const tm = {
    text: l1.text + "\r\n" + l2.text,
    rects: [...l1.rects, [0, 0, 0, 0], [0, 0, 0, 0], ...l2.rects],
    angles: [...l1.angles, -1, -1, ...l2.angles],
  };

  // Cursor sits on Line 1's right edge (nx = 0.200 + lineW), mid-gap between "word1" and "word2":
  // - vx = 0, vy ~ 0.015 from Line 1's '1'/'w' (vertical score = 0.015^2 = 0.000225)
  // - vx = 0.012, vy = 0 from Line 2's boxed space (buggy horizontal score = 0.012^2 = 0.000144,
  //   fixed vertical score = (0.012 * 4.5)^2 = 0.002916 >> 0.000225)
  const midGapY = 0.700 - 5 * glyphH - 1.8 * glyphH;
  const hitIdx = findNearestCharIndex(tm, 0.200 + lineW, midGapY, 1.414);
  assert.ok(
    hitIdx >= 0 && hitIdx < l1.text.length,
    `drag along Line 1 jumped to Line 2 (hitIdx=${hitIdx}, char=${JSON.stringify(tm.text[hitIdx])})`
  );

  // Also test when angles array is omitted completely (geometric vertical detection)
  const tmNoAngles = { text: tm.text, rects: tm.rects };
  const hitIdxNoAngles = findNearestCharIndex(tmNoAngles, 0.200 + lineW, midGapY, 1.414);
  assert.ok(
    hitIdxNoAngles >= 0 && hitIdxNoAngles < l1.text.length,
    `drag along Line 1 without angles jumped to Line 2 (hitIdx=${hitIdxNoAngles})`
  );

  // Triple-click (findParagraphBoundsAt) on the space inside Line 2 still selects Line 2's paragraph
  const l2SpaceIdx = l1.text.length + 2 + 5;
  assert.equal(tm.text[l2SpaceIdx], " ");
  const para = findParagraphBoundsAt(tm, l2SpaceIdx, 1.414);
  assert.ok(para !== null, "findParagraphBoundsAt on intra-line space should not return null");
  assert.equal(
    buildTextSelection(tm, para[0], para[1], 1.414).text,
    "abcde fghij"
  );
});

test("A.5: missing angle on first character of vertical rotated line inherits direction from following character", () => {
  const tm = {
    text: "(ABC)",
    rects: [
      [0.20, 0.60, 0.014, 0.010],
      [0.20, 0.59, 0.014, 0.010],
      [0.20, 0.58, 0.014, 0.010],
      [0.20, 0.57, 0.014, 0.010],
      [0.20, 0.56, 0.014, 0.010],
    ],
    angles: [-1, 270, 270, 270, 270],
  };
  const sel = buildTextSelection(tm, 0, tm.text.length - 1, 1.414);
  assert.equal(sel.text, "(ABC)");
  const word = findWordBoundsAt(tm, 2, 1.414);
  assert.deepEqual(word, [0, 4]);
});

test("A.6: narrow column joins prose words like 1.0.1 while keeping ordinal/index columns separate", () => {
  for (const [lines, expected] of [
    [["Đơn", "vị"], "Đơn vị"],
    [["Ghi", "chú"], "Ghi chú"],
    [["Số", "lượng"], "Số lượng"],
    [["Document", "approval", "status"], "Document approval status"],
  ]) {
    const { tm, aspect } = makeLineMap(lines);
    const sel = buildTextSelection(tm, 0, tm.text.length - 1, aspect);
    assert.equal(sel.text, expected, `expected ${JSON.stringify(lines)} to join to ${JSON.stringify(expected)}`);
  }

  for (const [lines, expected] of [
    [["1", "2", "3"], "1\n2\n3"],
    [["1.", "2.", "3."], "1.\n2.\n3."],
    [["(1)", "(2)"], "(1)\n(2)"],
    [["[1]", "[2]"], "[1]\n[2]"],
    [["1.1", "1.2"], "1.1\n1.2"],
    [["A", "B", "C"], "A\nB\nC"],
    [["a)", "b)", "đ)"], "a)\nb)\nđ)"],
    [["I", "II", "III", "IV"], "I\nII\nIII\nIV"],
    [["I.", "II."], "I.\nII."],
  ]) {
    const { tm, aspect } = makeLineMap(lines);
    const sel = buildTextSelection(tm, 0, tm.text.length - 1, aspect);
    assert.equal(sel.text, expected, `expected ordinal column ${JSON.stringify(lines)} to stay split`);
  }
});

test("B.5: 6000x4000 pt CAD drawing 2 pt period is preserved in selection and hit-testing", () => {
  const pageW = 6000;
  const pageH = 4000;
  const aspect = pageH / pageW;
  const glyphs = [
    ["1", 100.0, 1.1],
    [".", 101.1, 0.45], // w_norm = 7.5e-5 < 0.0001
    ["2", 101.6, 1.1],
    [" ", 102.7, 0.55],
    ["m", 103.3, 1.6],
    ["m", 105.0, 1.6],
  ];
  const tm = {
    text: glyphs.map(([c]) => c).join(""),
    rects: glyphs.map(([, x, w]) => [x / pageW, 100.0 / pageH, w / pageW, 2.0 / pageH]),
    angles: glyphs.map(() => 0),
    page_width_pt: pageW,
    page_height_pt: pageH,
  };

  const sel = buildTextSelection(tm, 0, tm.text.length - 1, aspect);
  assert.equal(sel.text, "1.2 mm");
  assert.ok(sel.rects.length >= 1, "selection must produce highlight rect");

  // Hit-testing right on the tiny period should select index 1 ('.')
  const dotHit = findNearestCharIndex(tm, 101.3 / pageW, 101.0 / pageH, aspect);
  assert.equal(dotHit, 1, "tiny 2 pt period on 6000 pt CAD sheet must be selectable");
});

test("Diem 2: tight-box punctuation prefixes on A4 do not split characters or insert bogus spaces", () => {
  const pageW = 595.28;
  const pageH = 841.89;
  const aspect = pageH / pageW;
  const cases = ["-10", '"Hi"', "--note", "__init", "...Hello"];
  for (const word of cases) {
    const chars = Array.from(word);
    const rects = [];
    const angles = [];
    let x = 72.0;
    for (const c of chars) {
      const isLowPunct = c === "-" || c === '"' || c === "_" || c === ".";
      const gw = isLowPunct ? 3.0 : 5.2;
      const gh = isLowPunct ? 1.0 : 7.5; // tight box 1.0 pt for punctuation, 7.5 pt for letters
      const gy = isLowPunct ? 125.0 : 120.0;
      rects.push([x / pageW, gy / pageH, gw / pageW, gh / pageH]);
      angles.push(0);
      x += gw + 0.55; // normal 0.55 pt sidebearing
    }
    const tm = { text: word, rects, angles };
    const sel = buildTextSelection(tm, 0, chars.length - 1, aspect);
    assert.equal(
      sel.text,
      word,
      `tight-box A4 line ${JSON.stringify(word)} got mangled into ${JSON.stringify(sel.text)}`
    );
  }
});

test("Diem 3: 50,000 consecutive spaces resolve orientation in O(N) under 50 ms", () => {
  const N = 50_000;
  const text = "A" + " ".repeat(N) + "B";
  const rects = new Array(N + 2);
  const angles = new Array(N + 2);
  rects[0] = [0.10, 0.20, 0.012, 0.015];
  angles[0] = 0;
  for (let i = 1; i <= N; i++) {
    rects[i] = [0, 0, 0, 0];
    angles[i] = -1;
  }
  rects[N + 1] = [0.20, 0.20, 0.012, 0.015];
  angles[N + 1] = 0;
  const tm = { text, rects, angles };

  const t0 = performance.now();
  const idx = findNearestCharIndex(tm, 0.105, 0.207, 1.414);
  const dt = performance.now() - t0;
  assert.equal(idx, 0);
  assert.ok(dt < 50, `O(N^2) regression: 50,000 spaces took ${dt.toFixed(1)} ms (limit 50 ms)`);
});

test("Diem 4: mixed horizontal and vertical lines pick winning line by true aspect-scaled distance", () => {
  const aspect = 1.414;
  // Horizontal "Horizontal" (indices 0..9) at x=0.20..0.40, y=0.50..0.515
  const hWord = "Horizontal";
  const vWord = "Vert1";
  let text = "";
  const rects = [];
  const angles = [];
  for (let i = 0; i < hWord.length; i++) {
    text += hWord[i];
    rects.push([0.20 + i * 0.02, 0.50, 0.018, 0.015]);
    angles.push(0);
  }
  text += "\r\n";
  rects.push([0, 0, 0, 0], [0, 0, 0, 0]);
  angles.push(-1, -1);
  // Vertical 270° "Vert1" (indices 12..16) at x=0.29..0.31, y=0.40..0.45 (bottom-to-top)
  for (let i = 0; i < vWord.length; i++) {
    text += vWord[i];
    rects.push([0.29, 0.44 - i * 0.01, 0.02, 0.009]);
    angles.push(270);
  }
  const tm = { text, rects, angles };

  // Cursor at (0.30, 0.485): 0.015 from Horizontal vs 0.035 from Vert1 (2.3x closer to Horizontal!)
  const hitH = findNearestCharIndex(tm, 0.30, 0.485, aspect);
  assert.equal(
    hitH,
    5,
    `cursor closer to Horizontal stole Vert1: got idx=${hitH} (${JSON.stringify(text[hitH])})`
  );

  // Cursor at (0.30, 0.460): 0.010 from Vert1 vs 0.040 from Horizontal (4x closer to Vert1!)
  const hitV = findNearestCharIndex(tm, 0.30, 0.460, aspect);
  assert.ok(
    hitV >= 12 && hitV < 17,
    `cursor closer to Vert1 missed Vert1: got idx=${hitV} (${JSON.stringify(text[hitV])})`
  );
});

test("Diem 17: vertical near-square glyphs without/truncated angles stay joined and double-click on boxed space selects word", () => {
  const aspect = 1.414;
  // (a) 270° VerticalUp "MWMW" with near-square boxes (w=0.020, h=0.014 -> h*aspect=0.0198 < w/1.05)
  const upRects = [0, 1, 2, 3].map((i) => [0.20, 0.50 - i * 0.015, 0.020, 0.014]);
  const tmUpNoAngles = { text: "MWMW", rects: upRects };
  assert.equal(buildTextSelection(tmUpNoAngles, 0, 3, aspect).text, "MWMW");
  // Truncated angles array (length 1 < 4)
  const tmUpTrunc = { text: "MWMW", rects: upRects, angles: [-1] };
  assert.equal(buildTextSelection(tmUpTrunc, 0, 3, aspect).text, "MWMW");

  // 90° VerticalDown "MWMW" with tight gap and missing angles
  const downRects = [0, 1, 2, 3].map((i) => [0.20, 0.30 + i * 0.015, 0.020, 0.014]);
  const tmDownNoAngles = { text: "MWMW", rects: downRects };
  assert.equal(buildTextSelection(tmDownNoAngles, 0, 3, aspect).text, "MWMW");

  // (b) Double-click on boxed ' ' (index 5) between "Hello" and "world"
  const { tm } = makeLineMap(["Hello world"]);
  assert.equal(tm.text[5], " ");
  const bounds = findWordBoundsAt(tm, 5, aspect);
  assert.ok(bounds !== null, "findWordBoundsAt on boxed intra-line space must not return null");
  assert.equal(buildTextSelection(tm, bounds[0], bounds[1], aspect).text, "Hello");
});


