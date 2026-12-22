import { invokeTracked as invoke, trackPromise } from "../utils/busy";
import { open, save } from "@tauri-apps/plugin-dialog";
import type {
  DocInfo,
  MdDiskChangeInfo,
  MdDocInfo,
  MdPdfExportConfig,
} from "../types";

export function isMarkdownPath(path: string): boolean {
  return /\.(md|markdown)$/i.test(path.trim());
}

export function isSupportedDocPath(path: string): boolean {
  return /\.(pdf|md|markdown)$/i.test(path.trim());
}

export const mdApi = {
  openMarkdown: (path: string) => invoke<MdDocInfo>("open_markdown", { path }),

  createBlankMarkdown: () => invoke<MdDocInfo>("create_blank_markdown"),

  updateMarkdownContent: (docId: string, content: string, dirty: boolish) =>
    invoke<void>("update_markdown_content", { docId, content, dirty: Boolean(dirty) }),

  saveMarkdown: (docId: string, content: string, targetPath?: string) =>
    invoke<MdDocInfo>("save_markdown", {
      docId,
      content,
      targetPath: targetPath ?? null,
    }),

  checkMarkdownDiskChanged: (docId: string) =>
    invoke<MdDiskChangeInfo>("check_markdown_disk_changed", { docId }),

  reloadMarkdown: (docId: string) => invoke<MdDocInfo>("reload_markdown", { docId }),

  closeMarkdown: (docId: string) => invoke<void>("close_markdown", { docId }),

  resolveRelativeDocPath: (docId: string, relPath: string) =>
    invoke<string>("resolve_relative_doc_path", { docId, relPath }),

  openExternalUrl: (url: string) => invoke<void>("open_external_url", { url }),

  exportMarkdownToHtml: (html: string, outputPath: string) =>
    invoke<string>("export_markdown_to_html", { html, outputPath }),

  exportMarkdownToPdf: (html: string, config: MdPdfExportConfig, outputPath: string) =>
    invoke<string>("export_markdown_to_pdf", { html, config, outputPath }),

  convertMarkdownToPdfTab: (html: string, config: MdPdfExportConfig, suggestedName: string) =>
    invoke<DocInfo>("convert_markdown_to_pdf_tab", {
      html,
      config,
      suggestedName,
    }),

  pickOpenDocuments: (multiple = true) =>
    trackPromise(
      open({
        multiple,
        filters: [
          { name: "PDF & Markdown", extensions: ["pdf", "md", "markdown"] },
          { name: "PDF Documents", extensions: ["pdf"] },
          { name: "Markdown Documents", extensions: ["md", "markdown"] },
        ],
      })
    ),

  pickSaveMd: (defaultName = "document.md") =>
    trackPromise(
      save({
        defaultPath: defaultName,
        filters: [{ name: "Markdown Document", extensions: ["md", "markdown"] }],
      })
    ),

  pickSaveHtml: (defaultName = "document.html") =>
    trackPromise(
      save({
        defaultPath: defaultName,
        filters: [{ name: "HTML Document", extensions: ["html", "htm"] }],
      })
    ),
};

type boolish = boolean;
