// Text people read (UI, dialogs, installer, README) must not use angle quotation marks such as
// U+00AB / U+00BB or doubled angle brackets: they look like code. Quote with curly quotes instead,
// or write the button or file name as it is.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

const MARKS =
  /[\u00AB\u00BB\u2039\u203A\u226A\u226B\u300A\u300B]|&[lr]aquo;|&[lr]saquo;|&#(?:171|187|8249|8250|x0*(?:ab|bb|2039|203a));|\\u\{?0*(?:ab|bb|2039|203a)\b/i;
const DOUBLED = /<<|>>/;

// Splits PDF text into words and paragraphs, so it has to know these characters.
const CHARACTER_TABLES = new Set(["src/utils/pdfTextCopy.ts"]);

function filesUnder(dir, extensions) {
  return fs
    .readdirSync(path.join(ROOT, dir), { recursive: true, withFileTypes: true })
    .filter((e) => e.isFile() && extensions.includes(path.extname(e.name)))
    .map((e) => path.relative(ROOT, path.join(e.parentPath, e.name)).replaceAll("\\", "/"));
}

const read = (file) => fs.readFileSync(path.join(ROOT, file), "utf8");
const lineAt = (source, index) => source.slice(0, index).split("\n").length;

/** Every string, template part and JSX text of a TypeScript file, with escapes resolved. */
function typescriptTexts(file, source) {
  const kind = file.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS;
  const tree = ts.createSourceFile(file, source, ts.ScriptTarget.Latest, true, kind);
  const texts = [];
  const visit = (node) => {
    if (ts.isStringLiteralLike(node) || ts.isTemplateLiteralToken(node) || ts.isJsxText(node)) {
      texts.push({ line: lineAt(source, node.getStart(tree)), text: node.text });
    }
    ts.forEachChild(node, visit);
  };
  visit(tree);
  return texts;
}

/** Every string literal of a Rust file; comments and character literals are skipped. */
function rustTexts(_file, source) {
  const token =
    /\/\/[^\n]*|\/\*[\s\S]*?\*\/|\bb?r(#*)"([\s\S]*?)"\1|"((?:[^"\\]|\\[\s\S])*)"|'(?:[^'\\\n]|\\(?:u\{[^}]*\}|x[0-9a-fA-F]{2}|.))'/g;
  const texts = [];
  for (const m of source.matchAll(token)) {
    const text = m[2] ?? m[3];
    if (text !== undefined) texts.push({ line: lineAt(source, m.index), text });
  }
  return texts;
}

/** A whole file, with comments blanked out so that line numbers stay right. */
const wholeText = (comment) => (_file, source) =>
  (comment ? source.replace(comment, (c) => c.replace(/[^\n]/g, " ")) : source)
    .split("\n")
    .map((text, i) => ({ line: i + 1, text }));

function problems(files, texts, patterns) {
  return files.flatMap((file) =>
    texts(file, read(file))
      .filter(({ text }) => patterns.some((p) => p.test(text)))
      .map(({ line, text }) => `${file}:${line}: ${text.trim().slice(0, 120)}`)
  );
}

function assertClean(files, texts, patterns) {
  assert.ok(files.length > 0, "no file was scanned");
  assert.deepEqual(problems(files, texts, patterns), []);
}

test("app interface text", () => {
  const files = filesUnder("src", [".ts", ".tsx"]).filter((f) => !CHARACTER_TABLES.has(f));
  assertClean(files, typescriptTexts, [MARKS, DOUBLED]);
  assertClean(["index.html", "update.html"], wholeText(/<!--[\s\S]*?-->/g), [MARKS]);
  assertClean(filesUnder("src", [".css"]), wholeText(/\/\*[\s\S]*?\*\//g), [MARKS]);
});

test("messages from the Rust side", () => {
  const shown = [...filesUnder("src-tauri/src", [".rs"]), ...filesUnder("crates/shell-preview/src", [".rs"])];
  assertClean(shown, rustTexts, [MARKS, DOUBLED]);
  // pdf-core writes PDF syntax, where doubled angle brackets delimit dictionaries.
  assertClean(filesUnder("crates/pdf-core/src", [".rs"]), rustTexts, [MARKS]);
});

test("installer and app metadata", () => {
  assertClean(["src-tauri/nsis/hooks.nsh"], wholeText(/^\s*;.*$/gm), [MARKS, DOUBLED]);
  assertClean(["src-tauri/tauri.conf.json", "package.json"], wholeText(null), [MARKS, DOUBLED]);
});

test("README and changelog", () => {
  assertClean(["README.md", "README.vi.md", "CHANGELOG.md"], wholeText(null), [MARKS]);
});

test("the scan itself finds the marks", () => {
  const ts1 = typescriptTexts("a.tsx", 'const a = "\\u00abx\\u00bb"; // \u00ab\nconst b = <p>a &laquo;b</p>; const c = 1 << 2;');
  assert.equal(ts1.filter((t) => MARKS.test(t.text)).length, 2);
  assert.equal(ts1.filter((t) => DOUBLED.test(t.text)).length, 0);
  const rs = rustTexts("a.rs", "// \u00ab\nlet a = '\u00ab'; let b = \"x \\u{ab}\"; let c = r#\"\u00bb \"q\" \"#; let d: &'a str = \">>\";");
  assert.equal(rs.filter((t) => MARKS.test(t.text)).length, 2);
  assert.equal(rs.filter((t) => DOUBLED.test(t.text)).length, 1);
  assert.ok(!MARKS.test("&lquo; “x” ‘y’ → ≥ <b>"));
});
