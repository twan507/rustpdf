import DOMPurify from "dompurify";
import hljs from "highlight.js/lib/common";
import MarkdownIt from "markdown-it";
import type { MdHeadingItem } from "../types";

type MdInstance = InstanceType<typeof MarkdownIt>;
type MdBlockRule = Parameters<MdInstance["block"]["ruler"]["before"]>[2];
type MdInlineRule = Parameters<MdInstance["inline"]["ruler"]["after"]>[2];

export interface MdFrontmatterResult {
  meta: Record<string, string>;
  body: string;
  bodyStartLine: number; // 0-based line offset of `body` inside original file
}

export interface MdDocStats {
  wordCount: number;
  charCount: number;
  lineCount: number;
  readingMinutes: number;
}

export interface MdParseResult {
  html: string;
  headings: MdHeadingItem[];
  meta: Record<string, string>;
  stats: MdDocStats;
}

function escapeHtml(s: string): string {
  return s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function slugifyHeading(text: string): string {
  const base = text
    .trim()
    .toLowerCase()
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/đ/g, "d")
    .replace(/[^a-z0-9\s-]/g, "")
    .replace(/\s+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-|-$/g, "");
  return base || "section";
}

export function parseFrontmatter(raw: string): MdFrontmatterResult {
  const normalized = raw.replace(/\r\n/g, "\n");
  if (!normalized.startsWith("---\n")) {
    return { meta: {}, body: normalized, bodyStartLine: 0 };
  }
  const rest = normalized.slice(4);
  const lines = rest.split("\n");
  let closeIdx = -1;
  for (let i = 0; i < lines.length; i++) {
    if (lines[i].trim() === "---" || lines[i].trim() === "...") {
      closeIdx = i;
      break;
    }
    if (i > 60) break;
  }
  if (closeIdx < 0) {
    return { meta: {}, body: normalized, bodyStartLine: 0 };
  }

  const meta: Record<string, string> = {};
  for (let i = 0; i < closeIdx; i++) {
    const ln = lines[i];
    const colon = ln.indexOf(":");
    if (colon <= 0) continue;
    const key = ln.slice(0, colon).trim().toLowerCase();
    let val = ln.slice(colon + 1).trim();
    if (
      (val.startsWith('"') && val.endsWith('"')) ||
      (val.startsWith("'") && val.endsWith("'"))
    ) {
      val = val.slice(1, -1);
    }
    if (key) meta[key] = val;
  }
  const body = lines.slice(closeIdx + 1).join("\n");
  return { meta, body, bodyStartLine: closeIdx + 2 };
}

export function computeMdStats(raw: string): MdDocStats {
  const trimmed = raw.trim();
  const lineCount = raw.length === 0 ? 0 : raw.split(/\r?\n/).length;
  const charCount = raw.length;
  const words = trimmed ? trimmed.split(/\s+/).filter(Boolean) : [];
  const wordCount = words.length;
  const readingMinutes = Math.max(1, Math.ceil(wordCount / 220));
  return { wordCount, charCount, lineCount, readingMinutes };
}

export function toggleTaskAtLine(markdown: string, line1Based: number): string {
  const lines = markdown.replace(/\r\n/g, "\n").split("\n");
  const idx = line1Based - 1;
  if (idx < 0 || idx >= lines.length) return markdown;
  const line = lines[idx];
  const m = line.match(/^(\s*(?:[-*+]|\d+\.)\s+\[)([ xX])(\]\s*.*)$/);
  if (!m) return markdown;
  const nextMark = m[2] === " " ? "x" : " ";
  lines[idx] = `${m[1]}${nextMark}${m[3]}`;
  return lines.join("\n");
}

function isExternalOrDataSrc(src: string): boolean {
  const s = src.trim().toLowerCase();
  return (
    s.startsWith("http://") ||
    s.startsWith("https://") ||
    s.startsWith("data:") ||
    s.startsWith("blob:") ||
    s.startsWith("#")
  );
}

export function resolveMdImageUrl(rawSrc: string, docId: string): string {
  const clean = rawSrc.trim();
  if (!clean || isExternalOrDataSrc(clean)) return clean;
  return `http://mdlocal.localhost/asset?doc=${encodeURIComponent(docId)}&path=${encodeURIComponent(clean)}`;
}

// Block rule for $$ ... $$ display math
const mathBlockRule: MdBlockRule = (state, startLine, endLine, silent) => {
  const startPos = state.bMarks[startLine] + state.tShift[startLine];
  const maxPos = state.eMarks[startLine];
  if (startPos + 2 > maxPos) return false;
  if (state.src.slice(startPos, startPos + 2) !== "$$") return false;

  const firstLineRest = state.src.slice(startPos + 2, maxPos).trim();
  let nextLine = startLine;
  let content = "";
  let foundClose = false;

  // Single-line $$ ... $$
  if (firstLineRest.endsWith("$$") && firstLineRest.length >= 2) {
    const inner = firstLineRest.slice(0, -2).trim();
    if (inner.length > 0 || firstLineRest === "$$") {
      if (silent) return true;
      const token = state.push("math_block", "div", 0);
      token.block = true;
      token.content = inner;
      token.map = [startLine, startLine + 1];
      state.line = startLine + 1;
      return true;
    }
  }

  while (nextLine + 1 < endLine) {
    nextLine++;
    const lineStart = state.bMarks[nextLine] + state.tShift[nextLine];
    const lineEnd = state.eMarks[nextLine];
    const lineText = state.src.slice(lineStart, lineEnd);
    const trimmed = lineText.trim();
    if (trimmed === "$$" || trimmed.endsWith("$$")) {
      const before = trimmed === "$$" ? "" : lineText.slice(0, lineText.lastIndexOf("$$"));
      if (before) content += (content ? "\n" : "") + before;
      foundClose = true;
      break;
    }
    content += (content ? "\n" : "") + state.src.slice(state.bMarks[nextLine], lineEnd);
  }

  if (!foundClose) return false;
  if (silent) return true;

  if (firstLineRest) {
    content = content ? `${firstLineRest}\n${content}` : firstLineRest;
  }

  state.line = nextLine + 1;
  const token = state.push("math_block", "div", 0);
  token.block = true;
  token.content = content.trim();
  token.map = [startLine, state.line];
  return true;
}

// Inline rule for $...$ math (avoids currency like "$100 and $200")
const mathInlineRule: MdInlineRule = (state, silent) => {
  const pos = state.pos;
  if (state.src.charCodeAt(pos) !== 0x24 /* $ */) return false;
  if (state.src.charCodeAt(pos + 1) === 0x24) return false; // skip $$
  if (pos > 0 && state.src.charCodeAt(pos - 1) === 0x5c /* \ */) return false;

  const afterOpen = state.src.charCodeAt(pos + 1);
  if (Number.isNaN(afterOpen) || afterOpen === 0x20 || afterOpen === 0x09 || afterOpen === 0x0a) {
    return false;
  }

  let match = pos + 1;
  while (match < state.posMax) {
    const ch = state.src.charCodeAt(match);
    if (ch === 0x0a) return false;
    if (ch === 0x5c) {
      match += 2;
      continue;
    }
    if (ch === 0x24) {
      // Must not be preceded by space and must not be followed by alphanumeric/digit
      const prev = state.src.charCodeAt(match - 1);
      const next = state.src.charCodeAt(match + 1);
      if (prev === 0x20 || prev === 0x09 || match === pos + 1) return false;
      if (!Number.isNaN(next) && next >= 0x30 && next <= 0x39) return false;

      const expr = state.src.slice(pos + 1, match);
      // Guard against "$100 to $200" style currency spans
      if (/^\d[\d,.\s]*$/.test(expr.trim())) return false;

      if (!silent) {
        const token = state.push("math_inline", "span", 0);
        token.markup = "$";
        token.content = expr.trim();
      }
      state.pos = match + 1;
      return true;
    }
    match++;
  }
  return false;
}

const CALLOUT_LABELS: Record<string, string> = {
  note: "Note",
  tip: "Tip",
  important: "Important",
  warning: "Warning",
  caution: "Caution",
};

function createMarkdownInstance(
  docId: string,
  bodyStartLine: number,
  headingsOut: MdHeadingItem[]
): MdInstance {
  const md = new MarkdownIt({
    html: true,
    linkify: true,
    typographer: true,
  });

  md.block.ruler.before("fence", "math_block", mathBlockRule, {
    alt: ["paragraph", "reference", "blockquote", "list"],
  });
  md.inline.ruler.after("escape", "math_inline", mathInlineRule);

  // Core rule: source line attrs, heading IDs, callouts, and interactive task checkboxes
  md.core.ruler.push("rustpdf_enrich", (state) => {
    const tokens = state.tokens;
    const usedSlugs = new Map<string, number>();

    for (let i = 0; i < tokens.length; i++) {
      const tok = tokens[i];
      if (tok.map && tok.nesting >= 0) {
        tok.attrSet("data-source-line", String(tok.map[0] + 1 + bodyStartLine));
      }

      // Headings
      if (tok.type === "heading_open") {
        const level = parseInt(tok.tag.slice(1), 10) || 1;
        const inlineTok = tokens[i + 1];
        const titleText =
          inlineTok && inlineTok.type === "inline"
            ? (inlineTok.children ?? [])
                .map((c) => (c.type === "text" || c.type === "code_inline" ? c.content : ""))
                .join("")
                .trim() || inlineTok.content.trim()
            : "";
        const base = slugifyHeading(titleText);
        const count = (usedSlugs.get(base) ?? 0) + 1;
        usedSlugs.set(base, count);
        const id = count === 1 ? base : `${base}-${count}`;
        tok.attrSet("id", id);
        const line = tok.map ? tok.map[0] + 1 + bodyStartLine : 1;
        headingsOut.push({ id, level, text: titleText || "Section", line });
      }

      // GitHub Callouts: > [!NOTE]
      if (tok.type === "blockquote_open") {
        // Look at first paragraph's inline token
        if (
          tokens[i + 1]?.type === "paragraph_open" &&
          tokens[i + 2]?.type === "inline" &&
          tokens[i + 2].children &&
          tokens[i + 2].children!.length > 0
        ) {
          const inlineTok = tokens[i + 2];
          const firstChild = inlineTok.children![0];
          if (firstChild.type === "text") {
            const m = firstChild.content.match(
              /^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\](?:\s*\n?|\s+)?/i
            );
            if (m) {
              const kind = m[1].toLowerCase();
              const label = CALLOUT_LABELS[kind] ?? kind.toUpperCase();
              tok.attrJoin("class", `md-callout md-callout-${kind}`);
              firstChild.content = firstChild.content.slice(m[0].length);
              if (!firstChild.content && inlineTok.children![1]?.type === "softbreak") {
                inlineTok.children!.splice(0, 2);
              }
              const hdrTok = new state.Token("html_block", "", 0);
              hdrTok.content = `<div class="md-callout-title">${escapeHtml(label)}</div>\n`;
              tokens.splice(i + 1, 0, hdrTok);
            }
          }
        }
      }

      // Task list items: - [ ] / - [x]
      if (tok.type === "list_item_open") {
        // Find first inline token inside this list_item
        for (let j = i + 1; j < tokens.length && tokens[j].type !== "list_item_close"; j++) {
          if (tokens[j].type === "inline" && tokens[j].children && tokens[j].children!.length > 0) {
            const first = tokens[j].children![0];
            if (first.type === "text") {
              const m = first.content.match(/^\[([ xX])\]\s+/);
              if (m) {
                const checked = m[1] !== " ";
                const taskLine = tok.map ? tok.map[0] + 1 + bodyStartLine : 1;
                tok.attrJoin("class", "md-task-item");
                first.content = first.content.slice(m[0].length);
                const cbTok = new state.Token("html_inline", "", 0);
                cbTok.content = `<input type="checkbox" class="md-task-cb" data-task-line="${taskLine}"${
                  checked ? " checked" : ""
                } />`;
                tokens[j].children!.unshift(cbTok);
              }
            }
            break;
          }
          if (tokens[j].type === "bullet_list_open" || tokens[j].type === "ordered_list_open") {
            break;
          }
        }
      }
    }
  });

  // Renderers for math, code/mermaid, images, tables
  md.renderer.rules.math_block = (tokens, idx) => {
    const t = tokens[idx];
    const line = t.attrGet("data-source-line");
    const lineAttr = line ? ` data-source-line="${escapeHtml(String(line))}"` : "";
    return `<div class="md-math-block" data-math="${escapeHtml(t.content)}"${lineAttr}>${escapeHtml(
      t.content
    )}</div>\n`;
  };

  md.renderer.rules.math_inline = (tokens, idx) => {
    const t = tokens[idx];
    return `<span class="md-math-inline" data-math="${escapeHtml(t.content)}">${escapeHtml(
      t.content
    )}</span>`;
  };

  md.renderer.rules.fence = (tokens, idx) => {
    const t = tokens[idx];
    const langRaw = (t.info || "").trim().split(/\s+/)[0] || "";
    const langLower = langRaw.toLowerCase();
    const line = t.attrGet("data-source-line");
    const lineAttr = line ? ` data-source-line="${escapeHtml(String(line))}"` : "";

    if (langLower === "mermaid") {
      return `<div class="md-mermaid-box" data-mermaid="${escapeHtml(t.content)}"${lineAttr}><pre class="md-mermaid-fallback">${escapeHtml(
        t.content
      )}</pre></div>\n`;
    }

    let highlighted = "";
    try {
      if (langLower && hljs.getLanguage(langLower)) {
        highlighted = hljs.highlight(t.content, { language: langLower, ignoreIllegals: true }).value;
      } else if (t.content.length <= 40_000) {
        highlighted = hljs.highlightAuto(t.content).value;
      } else {
        highlighted = escapeHtml(t.content);
      }
    } catch {
      highlighted = escapeHtml(t.content);
    }

    const langBadge = langRaw ? escapeHtml(langRaw.toUpperCase()) : "TEXT";
    return `<div class="md-code-wrap"${lineAttr}><div class="md-code-head"><span class="md-code-lang">${langBadge}</span><button type="button" class="md-code-copy" data-copy-code="1">Copy</button></div><pre><code class="hljs${
      langLower ? ` language-${escapeHtml(langLower)}` : ""
    }">${highlighted}</code></pre></div>\n`;
  };

  const defaultImage =
    md.renderer.rules.image ??
    ((tokens, idx, options, _env, self) => self.renderToken(tokens, idx, options));

  md.renderer.rules.image = (tokens, idx, options, env, self) => {
    const t = tokens[idx];
    const rawAttr = t.attrGet("src");
    const rawSrc = typeof rawAttr === "string" ? rawAttr : "";
    if (rawSrc && !isExternalOrDataSrc(rawSrc)) {
      t.attrSet("data-raw-src", rawSrc);
      t.attrSet("src", resolveMdImageUrl(rawSrc, docId));
    }
    return defaultImage(tokens, idx, options, env, self);
  };

  const defaultTableOpen =
    md.renderer.rules.table_open ??
    ((tokens, idx, options, _env, self) => self.renderToken(tokens, idx, options));
  const defaultTableClose =
    md.renderer.rules.table_close ??
    ((tokens, idx, options, _env, self) => self.renderToken(tokens, idx, options));

  md.renderer.rules.table_open = (tokens, idx, options, env, self) => {
    return `<div class="md-table-wrap"><button type="button" class="md-table-copy" data-copy-table="1">Copy TSV</button>${defaultTableOpen(
      tokens,
      idx,
      options,
      env,
      self
    )}`;
  };

  md.renderer.rules.table_close = (tokens, idx, options, env, self) => {
    return `${defaultTableClose(tokens, idx, options, env, self)}</div>\n`;
  };

  return md;
}

export function parseMarkdown(raw: string, docId: string): MdParseResult {
  const { meta, body, bodyStartLine } = parseFrontmatter(raw);
  const headings: MdHeadingItem[] = [];
  const md = createMarkdownInstance(docId, bodyStartLine, headings);
  const rendered = md.render(body);

  const cleanHtml = DOMPurify.sanitize(rendered, {
    ALLOW_DATA_ATTR: true,
    ADD_TAGS: ["input", "button", "mark"],
    ADD_ATTR: ["checked", "type", "class", "id", "title", "target", "rel"],
  });

  return {
    html: cleanHtml,
    headings,
    meta,
    stats: computeMdStats(raw),
  };
}

let katexLoaded: typeof import("katex").default | null = null;
let katexLoadPromise: Promise<typeof import("katex").default> | null = null;
let mermaidMod: typeof import("mermaid").default | null = null;
let mermaidLoadPromise: Promise<typeof import("mermaid").default> | null = null;
let mermaidRenderSeq = 0;

async function getKatex() {
  if (katexLoaded) return katexLoaded;
  if (!katexLoadPromise) {
    katexLoadPromise = Promise.all([
      import("katex"),
      import("katex/dist/katex.min.css"),
    ]).then(([mod]) => {
      katexLoaded = mod.default;
      return katexLoaded;
    });
  }
  return katexLoadPromise;
}

async function getMermaid() {
  if (mermaidMod) return mermaidMod;
  if (!mermaidLoadPromise) {
    mermaidLoadPromise = import("mermaid").then((mod) => {
      mermaidMod = mod.default;
      return mermaidMod;
    });
  }
  return mermaidLoadPromise;
}

export async function hydrateRichBlocks(
  rootEl: HTMLElement,
  theme: "light" | "dark"
): Promise<void> {
  const mathEls = Array.from(
    rootEl.querySelectorAll<HTMLElement>(".md-math-inline, .md-math-block")
  );
  if (mathEls.length > 0) {
    try {
      const katex = await getKatex();
      for (const el of mathEls) {
        const expr = el.dataset.math ?? "";
        const displayMode = el.classList.contains("md-math-block");
        try {
          katex.render(expr, el, {
            displayMode,
            throwOnError: false,
            strict: false,
          });
        } catch {
          // Leave raw fallback text intact
        }
      }
    } catch {
      // Keep fallback
    }
  }

  const mermaidEls = Array.from(rootEl.querySelectorAll<HTMLElement>(".md-mermaid-box"));
  if (mermaidEls.length > 0) {
    try {
      const mermaid = await getMermaid();
      mermaid.initialize({
        startOnLoad: false,
        theme: theme === "dark" ? "dark" : "default",
        securityLevel: "strict",
        fontFamily: '"Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif',
      });
      for (const el of mermaidEls) {
        const src = el.dataset.mermaid ?? "";
        if (!src.trim()) continue;
        try {
          const id = `rustpdf-mmd-${++mermaidRenderSeq}`;
          const { svg } = await mermaid.render(id, src);
          const cleanSvg = DOMPurify.sanitize(svg, {
            USE_PROFILES: { svg: true, svgFilters: true },
            ADD_TAGS: ["foreignObject"],
          });
          el.innerHTML = cleanSvg;
          el.classList.add("md-mermaid-rendered");
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          el.innerHTML = `<div class="md-mermaid-err">${escapeHtml(msg)}</div><pre class="md-mermaid-fallback">${escapeHtml(src)}</pre>`;
        }
      }
    } catch {
      // Keep fallback
    }
  }
}
