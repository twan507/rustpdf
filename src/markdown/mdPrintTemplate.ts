import type { MdHeadingItem, MdPdfTemplate } from "../types";
import { hydrateRichBlocks, parseMarkdown } from "./mdParser";

export interface BuildPrintHtmlOptions {
  title: string;
  author: string;
  markdown: string;
  docId: string;
  template: MdPdfTemplate;
  includeToc: boolean;
  pageSize: string;
  orientation: string;
  marginsMm: {
    top: number;
    right: number;
    bottom: number;
    left: number;
  };
  themeForMermaid?: "light" | "dark";
}

function escapeHtml(s: string): string {
  return s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

const fontDataUriCache = new Map<string, string>();

async function urlToDataUri(url: string): Promise<string | null> {
  const cached = fontDataUriCache.get(url);
  if (cached) return cached;
  try {
    const resp = await fetch(url);
    if (!resp.ok) return null;
    const blob = await resp.blob();
    const dataUri = await new Promise<string>((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result));
      reader.onerror = () => reject(reader.error);
      reader.readAsDataURL(blob);
    });
    fontDataUriCache.set(url, dataUri);
    return dataUri;
  } catch {
    return null;
  }
}

async function collectInlinedKatexCss(): Promise<string> {
  const katexChunks: string[] = [];
  for (const sheet of Array.from(document.styleSheets)) {
    let rules: CSSRuleList;
    try {
      rules = sheet.cssRules;
    } catch {
      continue;
    }
    let hasKatex = false;
    for (let i = 0; i < Math.min(rules.length, 40); i++) {
      const txt = rules[i].cssText;
      if (txt.includes("KaTeX") || txt.includes(".katex")) {
        hasKatex = true;
        break;
      }
    }
    if (!hasKatex) continue;

    const baseHref = sheet.href || window.location.href;
    for (const rule of Array.from(rules)) {
      let css = rule.cssText;
      if (css.startsWith("@font-face")) {
        // Embed only compact .woff2 font URLs so offscreen WebView2 renders formulas 100% offline
        const woff2Match = css.match(/url\((['"]?)([^)'"]+\.woff2[^)'"]*)\1\)/i);
        if (!woff2Match) continue;
        try {
          const absUrl = new URL(woff2Match[2], baseHref).href;
          const dataUri = await urlToDataUri(absUrl);
          if (dataUri) {
            css = css.replace(/src\s*:[^;]+;/i, `src: url("${dataUri}") format("woff2");`);
            katexChunks.push(css);
          }
        } catch {
          // Skip invalid URL
        }
      } else {
        katexChunks.push(css);
      }
    }
  }
  return katexChunks.join("\n");
}

function getTemplateCss(template: MdPdfTemplate): string {
  const isDark = template === "dark";
  const fontBody =
    template === "academic"
      ? '"Times New Roman", "Noto Serif", Georgia, serif'
      : template === "report"
      ? '"Segoe UI", "Calibri", "Arial", sans-serif'
      : '"Segoe UI Variable Text", "Segoe UI", system-ui, -apple-system, sans-serif';
  const fontHeading =
    template === "academic"
      ? '"Times New Roman", Georgia, serif'
      : '"Segoe UI", system-ui, sans-serif';

  const bg = isDark ? "#181c24" : "#ffffff";
  const text = isDark ? "#edf0f7" : "#1b1f27";
  const muted = isDark ? "#9aa3b2" : "#57606a";
  const border = isDark ? "#333a48" : "#d0d7de";
  const surfaceAlt = isDark ? "#232834" : "#f6f8fa";
  const accent =
    template === "report"
      ? "#1d4ed8"
      : template === "academic"
      ? "#1e293b"
      : isDark
      ? "#60a5fa"
      : "#0969da";
  const hljsBg = isDark ? "#1e222b" : "#f6f8fa";
  const hljsColor = isDark ? "#e6edf3" : "#24292f";

  return `
    :root { color-scheme: ${isDark ? "dark" : "light"}; }
    * { box-sizing: border-box; }
    html, body {
      margin: 0;
      padding: 0;
      background: ${bg};
      color: ${text};
      font-family: ${fontBody};
      font-size: ${template === "academic" ? "11.5pt" : "10.5pt"};
      line-height: 1.65;
      -webkit-print-color-adjust: exact;
      print-color-adjust: exact;
    }
    .md-print-doc {
      max-width: 100%;
      margin: 0 auto;
    }
    .md-print-cover-meta {
      margin-bottom: 16pt;
      padding-bottom: 10pt;
      border-bottom: 1.5pt solid ${accent};
    }
    .md-print-cover-title {
      font-family: ${fontHeading};
      font-size: 20pt;
      font-weight: 700;
      color: ${text};
      margin: 0 0 4pt 0;
    }
    .md-print-cover-sub {
      font-size: 9.5pt;
      color: ${muted};
    }
    .md-print-toc {
      margin: 0 0 22pt 0;
      padding: 12pt 14pt;
      background: ${surfaceAlt};
      border: 1px solid ${border};
      border-radius: 6pt;
      break-inside: avoid;
      page-break-after: always;
      break-after: page;
    }
    .md-print-toc-title {
      font-family: ${fontHeading};
      font-size: 13pt;
      font-weight: 700;
      margin: 0 0 8pt 0;
      color: ${accent};
    }
    .md-print-toc-list {
      list-style: none;
      margin: 0;
      padding: 0;
    }
    .md-print-toc-item {
      margin: 2.5pt 0;
      font-size: 9.8pt;
    }
    .md-print-toc-item a {
      color: ${text};
      text-decoration: none;
    }
    h1, h2, h3, h4, h5, h6 {
      font-family: ${fontHeading};
      font-weight: 700;
      line-height: 1.3;
      margin: 16pt 0 6pt 0;
      color: ${text};
      break-after: avoid;
      page-break-after: avoid;
    }
    h1 { font-size: 18pt; padding-bottom: 4pt; border-bottom: 1pt solid ${border}; }
    h2 { font-size: 14.5pt; padding-bottom: 3pt; border-bottom: 0.75pt solid ${border}; }
    h3 { font-size: 12.5pt; }
    h4 { font-size: 11pt; }
    p { margin: 0 0 9pt 0; orphans: 3; widows: 3; }
    a { color: ${accent}; text-decoration: underline; }
    ul, ol { margin: 0 0 9pt 0; padding-left: 18pt; }
    li { margin: 2pt 0; }
    li.md-task-item { list-style: none; margin-left: -14pt; }
    .md-task-cb { margin-right: 6pt; vertical-align: middle; }
    blockquote {
      margin: 10pt 0;
      padding: 6pt 12pt;
      border-left: 3pt solid ${accent};
      background: ${surfaceAlt};
      color: ${muted};
      break-inside: avoid;
    }
    .md-callout {
      margin: 10pt 0;
      padding: 8pt 12pt;
      border-left: 3.5pt solid ${accent};
      border-radius: 4pt;
      background: ${surfaceAlt};
      break-inside: avoid;
      color: ${text};
    }
    .md-callout-title { font-weight: 700; margin-bottom: 3pt; color: ${accent}; }
    .md-callout-tip { border-left-color: #16a34a; }
    .md-callout-tip .md-callout-title { color: #16a34a; }
    .md-callout-important { border-left-color: #9333ea; }
    .md-callout-important .md-callout-title { color: #9333ea; }
    .md-callout-warning { border-left-color: #d97706; }
    .md-callout-warning .md-callout-title { color: #d97706; }
    .md-callout-caution { border-left-color: #dc2626; }
    .md-callout-caution .md-callout-title { color: #dc2626; }
    code {
      font-family: "Cascadia Code", "Consolas", "Courier New", monospace;
      font-size: 0.9em;
      background: ${surfaceAlt};
      padding: 1pt 3.5pt;
      border-radius: 3pt;
    }
    .md-code-wrap {
      margin: 10pt 0;
      border: 1px solid ${border};
      border-radius: 5pt;
      overflow: hidden;
      background: ${hljsBg};
      break-inside: avoid;
    }
    .md-code-head {
      display: flex;
      justify-content: space-between;
      align-items: center;
      padding: 3pt 8pt;
      font-size: 8pt;
      font-weight: 600;
      color: ${muted};
      border-bottom: 1px solid ${border};
      background: ${surfaceAlt};
    }
    .md-code-copy, .md-table-copy { display: none !important; }
    .md-code-wrap pre {
      margin: 0;
      padding: 8pt 10pt;
      overflow-x: hidden;
      white-space: pre-wrap;
      word-break: break-word;
      font-size: 8.8pt;
      line-height: 1.45;
      color: ${hljsColor};
      background: transparent;
    }
    .md-code-wrap pre code { background: transparent; padding: 0; font-size: inherit; }
    .md-table-wrap { margin: 10pt 0; break-inside: avoid; }
    table { width: 100%; border-collapse: collapse; font-size: 9.5pt; }
    th, td { border: 0.75pt solid ${border}; padding: 5pt 7pt; text-align: left; vertical-align: top; }
    th { background: ${surfaceAlt}; font-weight: 700; }
    tr:nth-child(even) td { background: ${isDark ? "rgba(255,255,255,0.02)" : "rgba(0,0,0,0.015)"}; }
    img { max-width: 100%; height: auto; border-radius: 4pt; break-inside: avoid; }
    hr { border: none; border-top: 1pt solid ${border}; margin: 14pt 0; }
    .md-mermaid-box { margin: 12pt 0; text-align: center; break-inside: avoid; }
    .md-mermaid-box svg { max-width: 100%; height: auto; }
    .md-math-block { margin: 10pt 0; text-align: center; break-inside: avoid; }
    .hljs-keyword, .hljs-selector-tag { color: ${isDark ? "#ff7b72" : "#cf222e"}; }
    .hljs-string, .hljs-attr { color: ${isDark ? "#a5d6ff" : "#0a3069"}; }
    .hljs-title, .hljs-section, .hljs-function { color: ${isDark ? "#d2a8ff" : "#8250df"}; }
    .hljs-number, .hljs-literal, .hljs-variable { color: ${isDark ? "#79c0ff" : "#0550ae"}; }
    .hljs-comment, .hljs-quote { color: ${muted}; font-style: italic; }
  `;
}

export async function buildPrintHtml(
  opts: BuildPrintHtmlOptions
): Promise<{ html: string; headings: MdHeadingItem[] }> {
  const parsed = parseMarkdown(opts.markdown, opts.docId);

  // Hydrate KaTeX & Mermaid into an off-DOM sandbox so resulting SVG/KaTeX HTML is static & self-contained
  const sandbox = document.createElement("div");
  sandbox.innerHTML = parsed.html;
  const mermaidTheme: "light" | "dark" =
    opts.template === "dark" ? "dark" : opts.themeForMermaid ?? "light";
  await hydrateRichBlocks(sandbox, mermaidTheme);

  const hasMath = sandbox.querySelector(".katex") !== null;
  const katexCss = hasMath ? await collectInlinedKatexCss() : "";
  const bodyHtml = sandbox.innerHTML;

  const tocHtml =
    opts.includeToc && parsed.headings.length > 0
      ? `<nav class="md-print-toc">
          <div class="md-print-toc-title">Table of Contents</div>
          <ul class="md-print-toc-list">
            ${parsed.headings
              .map(
                (h) =>
                  `<li class="md-print-toc-item" style="padding-left:${(h.level - 1) * 12}pt"><a href="#${escapeHtml(
                    h.id
                  )}">${escapeHtml(h.text)}</a></li>`
              )
              .join("")}
          </ul>
        </nav>`
      : "";

  const displayTitle = (parsed.meta.title || opts.title || "Markdown Document").trim();
  const displayAuthor = (parsed.meta.author || opts.author || "").trim();
  const coverMeta =
    parsed.meta.title || parsed.meta.author || parsed.meta.date
      ? `<div class="md-print-cover-meta">
          <div class="md-print-cover-title">${escapeHtml(displayTitle)}</div>
          ${
            displayAuthor || parsed.meta.date
              ? `<div class="md-print-cover-sub">${[displayAuthor, parsed.meta.date]
                  .filter(Boolean)
                  .map(escapeHtml)
                  .join(" · ")}</div>`
              : ""
          }
        </div>`
      : "";

  const pageCss = `@page { size: ${opts.pageSize} ${opts.orientation}; margin: ${opts.marginsMm.top}mm ${opts.marginsMm.right}mm ${opts.marginsMm.bottom}mm ${opts.marginsMm.left}mm; }`;

  const html = `<!DOCTYPE html>
<html lang="vi">
<head>
  <meta charset="utf-8" />
  <title>${escapeHtml(displayTitle)}</title>
  <style>
    ${pageCss}
    ${getTemplateCss(opts.template)}
    ${katexCss}
  </style>
</head>
<body>
  <article class="md-print-doc">
    ${coverMeta}
    ${tocHtml}
    ${bodyHtml}
  </article>
</body>
</html>`;

  return { html, headings: parsed.headings };
}
