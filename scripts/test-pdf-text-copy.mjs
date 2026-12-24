import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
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

test("L5-B4: real PDFium spaces with explicit angle=0 still resolve findWordBoundsAt and findParagraphBoundsAt", () => {
  // Real PDFium output from render.rs::propagate_missing_angles sets angles[space] = 0
  for (const line of ["Hello world", "Hello  world", "Cộng hòa xã hội"]) {
    const { tm, aspect } = makeLineMap([line], { spaceAngle: 0 });
    for (let i = 0; i < tm.text.length; i++) {
      if (tm.text[i] !== " ") continue;
      const wb = findWordBoundsAt(tm, i, aspect);
      assert.ok(wb !== null, `findWordBoundsAt returned null at space idx=${i} in ${JSON.stringify(line)}`);
      const pb = findParagraphBoundsAt(tm, i, aspect);
      assert.ok(pb !== null, `findParagraphBoundsAt returned null at space idx=${i} in ${JSON.stringify(line)}`);
      assert.equal(buildTextSelection(tm, pb[0], pb[1], aspect).text, line.replace(/\s+/g, " "));
    }
  }
});

test("L5-B1: findNearestCharIndex matches 5129c35 identically on horizontal-only pages across dense point grids and handles mixed vertical hits", async () => {
  const src5129 = execFileSync("git", ["show", "5129c35:src/utils/pdfTextCopy.ts"], {
    encoding: "utf8",
  });
  const tmpFile = path.join(os.tmpdir(), `pdfTextCopy_5129c35_${process.pid}_${Date.now()}.mts`);
  fs.writeFileSync(tmpFile, src5129, "utf8");
  let mod5129;
  try {
    mod5129 = await import(pathToFileURL(tmpFile).href);
  } finally {
    fs.rmSync(tmpFile, { force: true });
  }
  const refNearest = mod5129.findNearestCharIndex;

  const isInsideCharBox = (tm, idx, nx, ny) => {
    if (idx < 0 || idx >= tm.rects.length) return false;
    const [rx, ry, rw, rh] = tm.rects[idx];
    return rw > 1e-6 && rh > 1e-6 && nx >= rx && nx <= rx + rw && ny >= ry && ny <= ry + rh;
  };

  const checkDenseGrid = (label, tm, aspect, x0, x1, y0, y1, nxSteps = 36, nySteps = 32) => {
    let mismatches = 0;
    let firstDetail = "";
    for (let iy = 0; iy <= nySteps; iy++) {
      const ny = y0 + ((y1 - y0) * iy) / nySteps;
      for (let ix = 0; ix <= nxSteps; ix++) {
        const nx = x0 + ((x1 - x0) * ix) / nxSteps;
        const got = findNearestCharIndex(tm, nx, ny, aspect);
        const ref = refNearest(tm, nx, ny);
        if (got !== ref) {
          // Only difference allowed is (a): cursor strictly inside `got`'s box while `ref` was not
          if (isInsideCharBox(tm, got, nx, ny) && !isInsideCharBox(tm, ref, nx, ny)) {
            continue;
          }
          mismatches += 1;
          if (!firstDetail) {
            firstDetail = `at (${nx.toFixed(4)}, ${ny.toFixed(4)}): got=${got}(${JSON.stringify(tm.text[got])}) ref5129=${ref}(${JSON.stringify(tm.text[ref])})`;
          }
        }
      }
    }
    assert.equal(mismatches, 0, `${label}: ${mismatches} grid mismatches vs 5129c35 (${firstDetail})`);
  };

  // Helper to build pt-based horizontal layouts
  const buildFromRuns = (pageW, pageH, runs) => {
    let text = "";
    const rects = [];
    const angles = [];
    for (let ri = 0; ri < runs.length; ri++) {
      const run = runs[ri];
      const cw = run.cw ?? 6.2;
      const ch = run.ch ?? 11.8;
      const slope = ((run.tiltDeg ?? 0) * Math.PI) / 180;
      const tanS = Math.tan(slope);
      const chars = Array.from(run.text);
      for (let ci = 0; ci < chars.length; ci++) {
        const x = run.x + ci * cw;
        const y = run.y + (x - run.x) * tanS;
        text += chars[ci];
        rects.push([x / pageW, y / pageH, (cw * 0.92) / pageW, ch / pageH]);
        angles.push(run.tiltDeg ?? 0);
      }
      if (ri + 1 < runs.length && run.newline !== false) {
        text += "\r\n";
        rects.push([0, 0, 0, 0], [0, 0, 0, 0]);
        angles.push(-1, -1);
      }
    }
    return { text, rects, angles, page_width_pt: pageW, page_height_pt: pageH };
  };

  // 1 & 2 & 3: Word 1.0x, 1.15x, 1.5x + short last line + first-line indent (A4 portrait & landscape)
  for (const [orient, pw, ph] of [
    ["A4-portrait", 595.28, 841.89],
    ["A4-landscape", 841.89, 595.28],
  ]) {
    const asp = ph / pw;
    for (const mult of [1.0, 1.15, 1.5]) {
      const step = 12.6 * mult;
      const tm = buildFromRuns(pw, ph, [
        { text: "Can cu Luat Dau tu cong va cac van ban huong dan thi hanh", x: 108, y: 120 },
        { text: "xet de nghi cua Phong Ke hoach tai To trinh so 128 ngay 12", x: 72, y: 120 + step },
        { text: "Ghi chu.", x: 72, y: 120 + step * 2 },
      ]);
      checkDenseGrid(
        `${orient} Word ${mult}x + indent + short-last`,
        tm,
        asp,
        40 / pw,
        460 / pw,
        105 / ph,
        (120 + step * 3) / ph
      );
    }
  }

  // 4: Two columns on A4 portrait
  {
    const pw = 595.28;
    const ph = 841.89;
    const runs = [];
    for (let r = 0; r < 5; r++) {
      runs.push({ text: `Cot trai dong thu ${r + 1} noi dung`, x: 55, y: 140 + r * 15 });
    }
    for (let r = 0; r < 5; r++) {
      runs.push({ text: `Cot phai dong thu ${r + 1} noi dung`, x: 320, y: 143 + r * 15 });
    }
    const tm = buildFromRuns(pw, ph, runs);
    checkDenseGrid("Two-column A4", tm, ph / pw, 40 / pw, 540 / pw, 125 / ph, 235 / ph);
  }

  // 5: Table with vertically-offset / merged center cell
  {
    const pw = 595.28;
    const ph = 841.89;
    const tm = buildFromRuns(pw, ph, [
      { text: "1.", x: 60, y: 200, ch: 12, newline: false },
      { text: "500.000", x: 460, y: 200, ch: 12 },
      { text: "Chi phi tu van thiet ke ban ve thi cong", x: 120, y: 205, ch: 12 },
    ]);
    checkDenseGrid("Table offset middle cell", tm, ph / pw, 50 / pw, 520 / pw, 190 / ph, 228 / ph);
    // Explicit direct-click inside 'a' of middle cell
    const aIdx = tm.text.indexOf("a");
    const [ax, ay, aw, ah] = tm.rects[aIdx];
    assert.equal(findNearestCharIndex(tm, ax + aw * 0.5, ay + ah * 0.5, ph / pw), aIdx);
  }

  // 6: Skewed OCR text layers 1.5° and 3.0° (char centers + dense grid)
  for (const tiltDeg of [1.5, 3.0]) {
    const pw = 595.28;
    const ph = 841.89;
    const tm = buildFromRuns(pw, ph, [
      { text: "Can cu Luat To chuc chinh quyen dia phuong ngay 19 thang 6 nam 2015", x: 50, y: 180, ch: 11.5, tiltDeg },
      { text: "Luat sua doi bo sung mot so dieu cua Luat To chuc Chinh phu ngay 22", x: 50, y: 194, ch: 11.5, tiltDeg },
      { text: "Can cu Nghi dinh so 30/2020/ND-CP ve cong tac van thu hanh chinh", x: 50, y: 208, ch: 11.5, tiltDeg },
      { text: "Xet de nghi cua Truong phong Ke hoach tai To trinh so 128 ngay 12", x: 50, y: 222, ch: 11.5, tiltDeg },
    ]);
    checkDenseGrid(`Skewed OCR ${tiltDeg}deg`, tm, ph / pw, 40 / pw, 550 / pw, 170 / ph, 265 / ph);
    // Every single boxed character center MUST select that exact character (0% line jumps!)
    for (let i = 0; i < tm.rects.length; i++) {
      const [rx, ry, rw, rh] = tm.rects[i];
      if (rw <= 1e-6 || rh <= 1e-6) continue;
      assert.equal(
        findNearestCharIndex(tm, rx + rw * 0.5, ry + rh * 0.5, ph / pw),
        i,
        `OCR ${tiltDeg}deg center click on char ${i} jumped`
      );
    }
  }

  // 7: Vietnamese single-spaced stacked diacritics & descenders overlapping AABB by 2.5 pt
  {
    const pw = 595.28;
    const ph = 841.89;
    const tm = buildFromRuns(pw, ph, [
      { text: "Quyết định", x: 72, y: 204, ch: 13.5 },
      { text: "Ệ Cộng hòa xã hội chủ nghĩa Việt Nam", x: 72, y: 215, ch: 13.5 },
    ]);
    checkDenseGrid("Vietnamese stacked diacritics", tm, ph / pw, 60 / pw, 360 / pw, 200 / ph, 236 / ph);
    const eIdx = tm.text.indexOf("Ệ");
    assert.equal(findNearestCharIndex(tm, 75 / pw, 216.4 / ph, ph / pw), eIdx);
  }

  // 8: Mixed horizontal + vertical 270° label crossing horizontal line gap -> direct hit on 'H' wins
  {
    const pw = 595.28;
    const ph = 841.89;
    const asp = ph / pw;
    let text = "";
    const rects = [];
    const angles = [];
    const addH = (s, x0, y0) => {
      for (let i = 0; i < s.length; i++) {
        text += s[i];
        rects.push([(x0 + i * 7) / pw, y0 / ph, 6.4 / pw, 12 / ph]);
        angles.push(0);
      }
    };
    addH("MaSo", 60, 180);
    addH("GhiChu", 420, 180);
    text += "\r\n";
    rects.push([0, 0, 0, 0], [0, 0, 0, 0]);
    angles.push(-1, -1);
    const vStr = "NHANH_DOC";
    let hCharIdx = -1;
    for (let i = 0; i < vStr.length; i++) {
      if (vStr[i] === "H") hCharIdx = text.length;
      text += vStr[i];
      rects.push([250 / pw, (220 - i * 10) / ph, 12 / pw, 9 / ph]);
      angles.push(270);
    }
    const tm = { text, rects, angles, page_width_pt: pw, page_height_pt: ph };
    const [hx, hy, hw, hh] = rects[hCharIdx];
    assert.equal(
      findNearestCharIndex(tm, hx + hw * 0.5, hy + hh * 0.5, asp),
      hCharIdx,
      "direct click on vertical label char 'H' crossing horizontal line gap must hit 'H'"
    );
  }
});

test("Image-OCR proportional PageTextMap: substring select, double-click word, triple-click line, two-column separation", () => {
  const pw = 595.28;
  const ph = 841.89;
  const asp = ph / pw;

  // Build proportional per-char boxes like build_page_text_map_from_ocr_words
  const buildOcrLines = (segments) => {
    let text = "";
    const rects = [];
    const angles = [];
    for (let si = 0; si < segments.length; si++) {
      if (si > 0) {
        text += "\n";
        rects.push([0, 0, 0, 0]);
        angles.push(-1);
      }
      const { str, x, y, w, h } = segments[si];
      const cps = Array.from(str);
      const cw = w / Math.max(1, cps.length);
      for (let i = 0; i < cps.length; i++) {
        text += cps[i];
        rects.push([x + i * cw, y, cw * 0.92, h]);
        angles.push(0);
      }
    }
    return { text, rects, angles, page_width_pt: pw, page_height_pt: ph, has_unrecognized_images: false };
  };

  // Single-column Vietnamese line + second line below
  const tm1 = buildOcrLines([
    { str: "Quyết định phê duyệt dự toán", x: 0.10, y: 0.20, w: 0.56, h: 0.02 },
    { str: "Điều 1. Nội dung thực hiện", x: 0.10, y: 0.26, w: 0.48, h: 0.02 },
  ]);
  // Drag across "phê duyệt" on line 1
  const sIdx = findNearestCharIndex(tm1, 0.32, 0.21, asp);
  const eIdx = findNearestCharIndex(tm1, 0.49, 0.21, asp);
  const sub = buildTextSelection(tm1, sIdx, eIdx, asp);
  assert.ok(sub.text.includes("phê") && sub.text.includes("duyệt"), `expected substring 'phê duyệt', got ${JSON.stringify(sub.text)}`);
  assert.ok(!sub.text.includes("Điều"), `drag on line 1 leaked to line 2: ${JSON.stringify(sub.text)}`);

  // Double-click selects single word
  const wordClick = findNearestCharIndex(tm1, 0.14, 0.21, asp);
  const wb = findWordBoundsAt(tm1, wordClick, asp);
  assert.ok(wb !== null);
  assert.equal(buildTextSelection(tm1, wb[0], wb[1], asp).text, "Quyết");

  // Triple-click selects whole line/paragraph
  const pb = findParagraphBoundsAt(tm1, wordClick, asp);
  assert.ok(pb !== null);
  assert.equal(buildTextSelection(tm1, pb[0], pb[1], asp).text, "Quyết định phê duyệt dự toán");

  // Two-column XY-cut ordered OCR map: left column lines first, right column lines second
  const tmCols = buildOcrLines([
    { str: "Cột trái dòng một", x: 0.08, y: 0.20, w: 0.32, h: 0.018 },
    { str: "Cột trái dòng hai", x: 0.08, y: 0.23, w: 0.32, h: 0.018 },
    { str: "Cột phải dòng một", x: 0.58, y: 0.20, w: 0.32, h: 0.018 },
    { str: "Cột phải dòng hai", x: 0.58, y: 0.23, w: 0.32, h: 0.018 },
  ]);
  const allCols = buildTextSelection(tmCols, 0, tmCols.rects.length - 1, asp).text;
  for (const line of allCols.split("\n")) {
    assert.ok(!(line.includes("trái") && line.includes("phải")), `two columns mixed on one line: ${JSON.stringify(allCols)}`);
  }
});

test("Image-OCR row-major tables & column-major prose/letterhead: horizontal row drag and buildTextSelection", () => {
  // Helper mirroring Rust build_page_text_map_from_ocr_words output format ('\t' between same-row cells, '\n' between rows/lines)
  const buildFromSegments = (pw, ph, segments) => {
    let text = "";
    const rects = [];
    const angles = [];
    for (let si = 0; si < segments.length; si++) {
      const seg = segments[si];
      if (si > 0) {
        text += seg.tab ? "\t" : "\n";
        rects.push([0, 0, 0, 0]);
        angles.push(-1);
      }
      const cps = Array.from(seg.str);
      const cw = seg.w / Math.max(1, cps.length);
      for (let i = 0; i < cps.length; i++) {
        text += cps[i];
        rects.push([seg.x + i * cw, seg.y, cw * 0.92, seg.h]);
        angles.push(0);
      }
    }
    return { text, rects, angles, page_width_pt: pw, page_height_pt: ph, has_unrecognized_images: false };
  };

  // 1. 5x5 borderless web list (varying Name lengths, tight column gap on longest row)
  {
    const pw = 800;
    const ph = 600;
    const asp = ph / pw;
    const colX = [32 / pw, 86 / pw, 188 / pw, 560 / pw, 665 / pw];
    const rows = [
      ["STT", "Mã", "Tên", "Phiên bản", "Ngày"],
      ["1", "PDF-01", "Lõi", "1.0.3", "24/12/2026"],
      ["2", "PDF-02", "Trình xử lý bản vẽ kỹ thuật PDFium", "2.1.0", "25/12/2026"],
      ["3", "OCR-03", "Nhận dạng tiếng Việt", "5.5.0", "26/12/2026"],
      ["4", "CMP-04", "Nén ảnh và luồng PDF theo mục tiêu dung lượng", "0.9.4", "27/12/2026"],
    ];
    const segs = [];
    for (let r = 0; r < rows.length; r++) {
      const y = (80 + r * 28) / ph;
      const h = 12 / ph;
      for (let c = 0; c < 5; c++) {
        const str = rows[r][c];
        const w = (str.length * 6.5) / pw;
        segs.push({ str, x: colX[c], y, w, h, tab: c > 0 });
      }
    }
    const tm = buildFromSegments(pw, ph, segs);

    // Drag horizontally from Col 0 to Col 4 of Row 2 (index 2)
    const y2 = (80 + 2 * 28 + 6) / ph;
    const iStart = findNearestCharIndex(tm, colX[0] + 0.002, y2, asp);
    const iEnd = findNearestCharIndex(tm, colX[4] + 0.08, y2, asp);
    const sel = buildTextSelection(tm, iStart, iEnd, asp);
    assert.equal(sel.text, "2 PDF-02 Trình xử lý bản vẽ kỹ thuật PDFium 2.1.0 25/12/2026");
    // Every highlight rect must stay strictly inside Row 2's vertical band (no highlighting Row 1 or Row 3)
    assert.ok(sel.rects.length >= 5, `expected separate cell highlight rects, got ${sel.rects.length}`);
    for (const r of sel.rects) {
      assert.ok(
        Math.abs(r.y - (80 + 2 * 28) / ph) < 0.01,
        `Row 2 horizontal drag highlighted another row: rect=${JSON.stringify(r)}`
      );
    }

    // Selecting all 5 rows (even when Row 4 has narrow gap < 0.045) keeps all 5 rows on 5 separate lines
    const allSel = buildTextSelection(tm, 0, tm.rects.length - 1, asp);
    const allLines = allSel.text.split("\n");
    assert.equal(allLines.length, 5, `expected 5 separate rows when copying whole 5x5 table, got ${JSON.stringify(allSel.text)}`);
    assert.equal(allLines[4], "4 CMP-04 Nén ảnh và luồng PDF theo mục tiêu dung lượng 0.9.4 27/12/2026");

    // Compact 5x5 table where EVERY column gap is narrow (0.025 < 0.045): tab separator still keeps rows separate
    const compactSegs = [];
    const compactRows = [
      ["01", "A101", "Hạng mục bê tông cốt thép móng", "1.0", "12/01"],
      ["02", "A102", "Hạng mục xây tường bao che tầng", "1.2", "15/01"],
    ];
    for (let r = 0; r < compactRows.length; r++) {
      let cx = 0.05;
      const y = (120 + r * 20) / ph;
      const h = 11 / ph;
      for (let c = 0; c < 5; c++) {
        const str = compactRows[r][c];
        const w = (str.length * 6.5) / pw;
        compactSegs.push({ str, x: cx, y, w, h, tab: c > 0 });
        cx += w + 0.025; // strictly < 0.045 on every gutter
      }
    }
    const compactTm = buildFromSegments(pw, ph, compactSegs);
    const compactAll = buildTextSelection(compactTm, 0, compactTm.rects.length - 1, asp).text.split("\n");
    assert.equal(compactAll.length, 2, `compact tab-separated rows must not collapse into 1 line: ${JSON.stringify(compactAll)}`);
    assert.equal(compactAll[0], "01 A101 Hạng mục bê tông cốt thép móng 1.0 12/01");
    assert.equal(compactAll[1], "02 A102 Hạng mục xây tường bao che tầng 1.2 15/01");
  }

  // 2. 3x3 bordered table with a 2-line wrapped cell in Row 1 Col 1
  {
    const pw = 595.28;
    const ph = 841.89;
    const asp = ph / pw;
    const h = 11 / ph;
    const segs = [
      { str: "STT", x: 40 / pw, y: 120 / ph, w: 24 / pw, h, tab: false },
      { str: "Nội dung công việc", x: 110 / pw, y: 120 / ph, w: 120 / pw, h, tab: true },
      { str: "Thành tiền", x: 460 / pw, y: 120 / ph, w: 66 / pw, h, tab: true },
      { str: "01", x: 40 / pw, y: 152 / ph, w: 16 / pw, h, tab: false },
      { str: "Thiết kế bản vẽ", x: 110 / pw, y: 152 / ph, w: 105 / pw, h, tab: true },
      { str: "thi công xây dựng", x: 110 / pw, y: 167 / ph, w: 112 / pw, h, tab: false },
      { str: "150.000", x: 460 / pw, y: 152 / ph, w: 50 / pw, h, tab: true },
      { str: "02", x: 40 / pw, y: 202 / ph, w: 16 / pw, h, tab: false },
      { str: "Giám sát công trình", x: 110 / pw, y: 202 / ph, w: 125 / pw, h, tab: true },
      { str: "240.000", x: 460 / pw, y: 202 / ph, w: 50 / pw, h, tab: true },
    ];
    const tm = buildFromSegments(pw, ph, segs);
    const iStart = findNearestCharIndex(tm, 42 / pw, 157 / ph, asp);
    const iEnd = findNearestCharIndex(tm, 508 / pw, 157 / ph, asp);
    const sel = buildTextSelection(tm, iStart, iEnd, asp);
    assert.ok(
      sel.text.includes("01") &&
        sel.text.includes("Thiết kế bản vẽ") &&
        sel.text.includes("thi công xây dựng") &&
        sel.text.includes("150.000"),
      `Row 1 with 2-line cell missing expected content: ${JSON.stringify(sel.text)}`
    );
    assert.ok(
      !sel.text.includes("02") && !sel.text.includes("Giám sát") && !sel.text.includes("STT"),
      `Row 1 drag leaked into other rows: ${JSON.stringify(sel.text)}`
    );
    for (const r of sel.rects) {
      assert.ok(r.y >= 145 / ph && r.y <= 185 / ph, `Row 1 rect escaped row band: ${JSON.stringify(r)}`);
    }
  }

  // 3. 2-column key-value table (label & value)
  {
    const pw = 595.28;
    const ph = 841.89;
    const asp = ph / pw;
    const h = 11.5 / ph;
    const kv = [
      ["Họ và tên", "Nguyễn Văn An"],
      ["Chức vụ", "Kỹ sư xây dựng"],
      ["Đơn vị công tác", "Ban Quản lý dự án"],
      ["Ngày ký", "24/12/2026"],
    ];
    const segs = [];
    for (let r = 0; r < kv.length; r++) {
      const y = (140 + r * 24) / ph;
      segs.push({ str: kv[r][0], x: 50 / pw, y, w: (kv[r][0].length * 6.0) / pw, h, tab: false });
      segs.push({ str: kv[r][1], x: 240 / pw, y, w: (kv[r][1].length * 6.0) / pw, h, tab: true });
    }
    const tm = buildFromSegments(pw, ph, segs);
    const yRow1 = (140 + 24 + 6) / ph;
    const iStart = findNearestCharIndex(tm, 52 / pw, yRow1, asp);
    const iEnd = findNearestCharIndex(tm, 330 / pw, yRow1, asp);
    const sel = buildTextSelection(tm, iStart, iEnd, asp);
    assert.equal(sel.text, "Chức vụ Kỹ sư xây dựng");
    for (const r of sel.rects) {
      assert.ok(Math.abs(r.y - (140 + 24) / ph) < 0.01, `2-col KV row drag highlighted another row: ${JSON.stringify(r)}`);
    }
    const allKv = buildTextSelection(tm, 0, tm.rects.length - 1, asp).text.split("\n");
    assert.equal(allKv.length, 4, `expected 4 separate rows for 2-col KV table, got ${JSON.stringify(allKv)}`);
  }

  // 4. Official Vietnamese letterhead (column-major: left agency block then right national motto block)
  {
    const pw = 595.28;
    const ph = 841.89;
    const asp = ph / pw;
    const h = 11.5 / ph;
    const segs = [
      { str: "ỦY BAN NHÂN DÂN TỈNH A", x: 40 / pw, y: 60 / ph, w: 180 / pw, h, tab: false },
      { str: "SỞ XÂY DỰNG", x: 85 / pw, y: 78 / ph, w: 90 / pw, h, tab: false },
      { str: "Số: 123/QĐ-SXD", x: 75 / pw, y: 102 / ph, w: 110 / pw, h, tab: false },
      { str: "CỘNG HÒA XÃ HỘI CHỦ NGHĨA VIỆT NAM", x: 315 / pw, y: 60 / ph, w: 240 / pw, h, tab: false },
      { str: "Độc lập - Tự do - Hạnh phúc", x: 350 / pw, y: 78 / ph, w: 170 / pw, h, tab: false },
      { str: "Hà Nội, ngày 24 tháng 12 năm 2026", x: 335 / pw, y: 102 / ph, w: 200 / pw, h, tab: false },
    ];
    const tm = buildFromSegments(pw, ph, segs);
    const iStart = findNearestCharIndex(tm, 320 / pw, 65 / ph, asp);
    const iEnd = findNearestCharIndex(tm, 530 / pw, 108 / ph, asp);
    const sel = buildTextSelection(tm, iStart, iEnd, asp);
    assert.equal(
      sel.text,
      "CỘNG HÒA XÃ HỘI CHỦ NGHĨA VIỆT NAM\nĐộc lập - Tự do - Hạnh phúc\nHà Nội, ngày 24 tháng 12 năm 2026"
    );
    assert.ok(!sel.text.includes("SỞ XÂY DỰNG"), `letterhead drag mixed columns: ${JSON.stringify(sel.text)}`);
  }
});




