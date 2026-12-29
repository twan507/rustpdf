// The What's new list in the app: every version has its entry, short enough to read, in both languages.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const read = (file) => fs.readFileSync(path.join(ROOT, file), "utf8");
const code = ts.transpileModule(read("src/release-notes.ts"), {
  compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
}).outputText;
const { RELEASE_NOTES } = await import(`data:text/javascript,${encodeURIComponent(code)}`);

test("the version being built comes first, and versions and dates match CHANGELOG.md", () => {
  assert.equal(RELEASE_NOTES[0].version, JSON.parse(read("package.json")).version);
  const changelog = [...read("CHANGELOG.md").matchAll(/^## \[(\d+\.\d+\.\d+)\] - (\S+)/gm)].map((m) => `${m[1]} ${m[2]}`);
  const oldest = changelog.findIndex((v) => v.startsWith("1.0.0 "));
  assert.deepEqual(RELEASE_NOTES.map((r) => `${r.version} ${r.date}`), changelog.slice(0, oldest + 1));
});

test("each version has one to six short lines, the same ones in both languages", () => {
  for (const { version, notes } of RELEASE_NOTES) {
    const shape = (lang) => ["new", "better", "fixed"].map((kind) => notes[lang][kind]?.length ?? 0);
    assert.deepEqual(shape("vi"), shape("en"), `${version}: languages differ`);
    const count = shape("vi").reduce((a, b) => a + b);
    assert.ok(count >= 1 && count <= 6, `${version}: ${count} lines`);
    for (const line of [notes.vi, notes.en].flatMap((n) => Object.values(n).flat())) {
      assert.ok(line.length <= 120, `${version}: ${line.length} characters: ${line}`);
      assert.doesNotMatch(line, /[`_\\]|\.(rs|tsx?|mjs|dll)\b|\w\(\)/, `${version}: technical name: ${line}`);
    }
  }
});
