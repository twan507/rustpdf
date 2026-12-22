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



