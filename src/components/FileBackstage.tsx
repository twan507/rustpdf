import React, { useEffect, useMemo, useState } from "react";
import {
  ArrowLeft,
  Camera,
  CopyPlus,
  FileArchive,
  FileOutput,
  FilePlus2,
  FileText,
  Folder,
  FolderOpen,
  Image as ImageIcon,
  Layers,
  Lock,
  Monitor,
  Printer,
  RefreshCw,
  Save,
  SaveAll,
  ShieldCheck,
  X,
} from "lucide-react";
import { pdfApi } from "../api/pdfApi";
import { isMarkdownPath } from "../api/mdApi";
import { strings, type Lang } from "../i18n/vi";
import { CompressPanel, useCompressController } from "./CompressPanel";
import { UpdatePanel, type UpdateController } from "./UpdateUi";
import type {
  CompressPreset,
  DefaultPdfAppStatus,
  DocInfo,
  DocKind,
  ModalKind,
  RecentFileEntry,
  ShellPreviewStatus,
} from "../types";

export type BackstageSection = "open" | "create" | "save_as" | "export" | "optimize" | "explorer" | "update";

export interface FileBackstageProps {
  lang: Lang;
  updates: UpdateController;
  doc: DocInfo | null;
  docKind?: DocKind;
  currentPage: number;
  initialSection?: BackstageSection;
  recentFiles: RecentFileEntry[];
  onClose: () => void;
  onOpenFiles: () => Promise<void> | void;
  onOpenPath: (path: string) => Promise<void> | void;
  onNewBlank: () => Promise<void> | void;
  onNewMarkdown?: () => Promise<void> | void;
  onSave: () => Promise<void> | void;
  onSaveAs?: () => Promise<void> | void;
  onOpenModal: (m: ModalKind) => void;
  onDocUpdated: (doc: DocInfo, toast?: string) => void;
  onCloseDoc: () => void;
  onNotify: (msg: string) => void;
}

type SaveVariant = "standard" | "flattened" | "compressed" | "encrypted";
type ExportSubTab = "image" | "text";

function extractParentDir(filePath: string): string | null {
  const idx = Math.max(filePath.lastIndexOf("\\"), filePath.lastIndexOf("/"));
  if (idx <= 0) return null;
  return filePath.slice(0, idx);
}

export const FileBackstage: React.FC<FileBackstageProps> = ({
  lang,
  updates,
  doc,
  docKind = "pdf",
  currentPage,
  initialSection = "open",
  recentFiles,
  onClose,
  onOpenFiles,
  onOpenPath,
  onNewBlank,
  onNewMarkdown,
  onSave,
  onSaveAs,
  onOpenModal,
  onDocUpdated,
  onCloseDoc,
  onNotify,
}) => {
  const t = strings[lang];
  const isMdDoc = docKind === "markdown";

  const [section, setSection] = useState<BackstageSection>(() => {
    if (!doc && (initialSection === "save_as" || initialSection === "export" || initialSection === "optimize")) {
      return "open";
    }
    return initialSection;
  });

  // Save As state
  const [saveVariant, setSaveVariant] = useState<SaveVariant>("standard");
  const [saveCompPreset, setSaveCompPreset] = useState<CompressPreset>("balanced");
  const [encPassword, setEncPassword] = useState("");
  const [encConfirm, setEncConfirm] = useState("");
  const [busy, setBusy] = useState(false);

  // Export state
  const [exportSub, setExportSub] = useState<ExportSubTab>("image");
  const [exportImgFmt, setExportImgFmt] = useState<"png" | "jpg">("png");
  const [exportDpi, setExportDpi] = useState<number>(150);
  const [exportScopeAll, setExportScopeAll] = useState(true);

  const compressCtrl = useCompressController(
    section === "optimize",
    doc,
    onDocUpdated,
    onNotify,
    lang
  );

  // Explorer Preview & Default PDF App state
  const [explorerStatus, setExplorerStatus] = useState<ShellPreviewStatus | null>(null);
  const [defaultPdfStatus, setDefaultPdfStatus] = useState<DefaultPdfAppStatus | null>(null);

  useEffect(() => {
    if (section !== "explorer") return;
    let alive = true;
    pdfApi
      .getShellPreviewStatus()
      .then((st) => {
        if (alive) setExplorerStatus(st);
      })
      .catch((err) => {
        if (alive) onNotify(t.errGeneric(String(err)));
      });
    pdfApi
      .getDefaultPdfStatus()
      .then((st) => {
        if (alive) setDefaultPdfStatus(st);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [section, onNotify, t]);

  const recentFolders = useMemo(() => {
    const seen = new Set<string>();
    const folders: string[] = [];
    for (const rf of recentFiles) {
      const dir = extractParentDir(rf.path);
      if (dir && !seen.has(dir)) {
        seen.add(dir);
        folders.push(dir);
      }
      if (folders.length >= 5) break;
    }
    return folders;
  }, [recentFiles]);

  const allPages = useMemo(
    () => (doc ? Array.from({ length: doc.page_count }, (_, i) => i) : []),
    [doc]
  );

  const handleExecuteSaveVariant = async (preferredDir?: string) => {
    if (!doc || busy) return;
    if (saveVariant === "encrypted") {
      if (!encPassword) {
        onNotify(t.securityPwEmpty);
        return;
      }
      if (encPassword !== encConfirm) {
        onNotify(t.securityPwMismatch);
        return;
      }
    }

    const baseName = doc.file_name.replace(/\.pdf$/i, "");
    const suffix =
      saveVariant === "flattened"
        ? "_flattened.pdf"
        : saveVariant === "compressed"
        ? "_compressed.pdf"
        : saveVariant === "encrypted"
        ? "_protected.pdf"
        : ".pdf";
    const defaultPath = preferredDir
      ? `${preferredDir.replace(/[\\/]+$/, "")}\\${baseName}${suffix}`
      : `${baseName}${suffix}`;

    setBusy(true);
    try {
      const outPath = await pdfApi.pickSavePdf(defaultPath);
      if (!outPath) return;

      if (saveVariant === "standard") {
        const updated = await pdfApi.saveDoc(doc.doc_id, outPath);
        onDocUpdated(updated, t.toastSavedAt(outPath));
      } else {
        const updated = await pdfApi.saveDocVariant(
          doc.doc_id,
          outPath,
          saveVariant === "flattened",
          saveVariant === "compressed" ? saveCompPreset : null,
          saveVariant === "encrypted" ? encPassword : null
        );
        onDocUpdated(updated, t.toastSavedVariant);
      }
      onClose();
    } catch (err) {
      onNotify(t.errSave(String(err)));
    } finally {
      setBusy(false);
    }
  };

  const handleExecuteExport = async () => {
    if (!doc || busy) return;
    const pages = exportScopeAll ? allPages : [currentPage];
    setBusy(true);
    try {
      if (exportSub === "text") {
        const out = await pdfApi.pickSaveTxt(`${doc.file_name.replace(/\.pdf$/i, "")}.txt`);
        if (!out) return;
        const saved = await pdfApi.exportDocToText(doc.doc_id, pages, out);
        onNotify(t.toastExportedText(saved));
      } else {
        const dir = await pdfApi.pickFolder();
        if (!dir || Array.isArray(dir)) return;
        const files = await pdfApi.exportPagesToImages(
          doc.doc_id,
          pages,
          dir,
          exportImgFmt,
          exportDpi
        );
        onNotify(t.toastExportedImages(files.length, dir));
      }
      onClose();
    } catch (err) {
      onNotify(t.errExport(String(err)));
    } finally {
      setBusy(false);
    }
  };

  const handleExecuteOptimize = async () => {
    await compressCtrl.runCompress(() => onClose());
  };

  return (
    <div className="file-backstage" onClick={onClose}>
      <div className="file-backstage-panel" onClick={(e) => e.stopPropagation()}>
        {/* Left Navigation Column */}
        <div className="backstage-nav">
          <button
            type="button"
            className="backstage-back-btn"
            data-tool="backstage-back"
            onClick={onClose}
          >
            <ArrowLeft size={15} />
            <span>{t.backstageBack}</span>
          </button>

          <button
            type="button"
            className={`backstage-item ${section === "open" ? "active" : ""}`}
            onClick={() => setSection("open")}
          >
            <FolderOpen size={15} />
            <span>{t.openFile}</span>
          </button>

          <button
            type="button"
            data-tool="backstage-create"
            className={`backstage-item ${section === "create" ? "active" : ""}`}
            onClick={() => setSection("create")}
          >
            <FilePlus2 size={15} />
            <span>{t.bsCreate}</span>
          </button>

          <button
            type="button"
            className="backstage-item"
            disabled={!doc}
            onClick={() => {
              onClose();
              void onSave();
            }}
          >
            <Save size={15} />
            <span>{t.save}</span>
          </button>

          <button
            type="button"
            className={`backstage-item ${section === "save_as" ? "active" : ""}`}
            data-tool="backstage-save-as"
            disabled={!doc}
            onClick={() => {
              if (isMdDoc && onSaveAs) {
                onClose();
                void onSaveAs();
                return;
              }
              setSection("save_as");
            }}
          >
            <SaveAll size={15} />
            <span>{t.saveAs}</span>
          </button>

          <button
            type="button"
            className="backstage-item"
            disabled={!doc}
            onClick={() => {
              onClose();
              onOpenModal(isMdDoc ? "md_export" : "print");
            }}
          >
            <Printer size={15} />
            <span>{t.printBtn}</span>
          </button>

          <button
            type="button"
            className={`backstage-item ${section === "export" ? "active" : ""}`}
            data-tool="backstage-export"
            disabled={!doc}
            onClick={() => {
              if (isMdDoc) {
                onClose();
                onOpenModal("md_export");
                return;
              }
              setSection("export");
            }}
          >
            <FileOutput size={15} />
            <span>{t.exportBtn}</span>
          </button>

          <button
            type="button"
            className={`backstage-item ${section === "optimize" ? "active" : ""}`}
            data-tool="backstage-optimize"
            disabled={!doc || isMdDoc}
            onClick={() => setSection("optimize")}
          >
            <FileArchive size={15} />
            <span>{t.bsOptimize}</span>
          </button>

          <button
            type="button"
            className="backstage-item"
            disabled={!doc || isMdDoc}
            onClick={() => {
              onClose();
              onOpenModal("doc_info");
            }}
          >
            <ShieldCheck size={15} />
            <span>{t.docInfoBtn}</span>
          </button>

          <button
            type="button"
            className={`backstage-item ${section === "explorer" ? "active" : ""}`}
            data-tool="backstage-explorer"
            onClick={() => setSection("explorer")}
          >
            <Monitor size={15} />
            <span>{t.bsExplorerSection}</span>
          </button>

          <button
            type="button"
            className={`backstage-item ${section === "update" ? "active" : ""}`}
            data-tool="backstage-update"
            onClick={() => setSection("update")}
          >
            <RefreshCw size={15} />
            <span>{t.bsUpdateSection}</span>
          </button>

          <button
            type="button"
            className="backstage-item"
            disabled={!doc}
            onClick={() => {
              onCloseDoc();
              onClose();
            }}
          >
            <X size={15} />
            <span>{t.backstageCloseDoc}</span>
          </button>
        </div>

        {/* Right Interactive Content Pane */}
        <div className="backstage-content">
          {section === "open" && (
            <>
              <h3 className="backstage-section-title">{t.openFile}</h3>
              <button
                type="button"
                className="backstage-browse-card"
                onClick={() => {
                  onClose();
                  void onOpenFiles();
                }}
              >
                <FolderOpen size={22} />
                <div>
                  <div className="backstage-browse-title">{t.backstageBrowse}</div>
                  <div className="backstage-browse-sub">{t.backstageBrowseSub}</div>
                </div>
              </button>

              <div className="backstage-recent-head">{t.recentFilesTitle}</div>
              {recentFiles.length > 0 ? (
                <div className="recent-files-list">
                  {recentFiles.map((rf) => {
                    const isMd = isMarkdownPath(rf.path);
                    return (
                      <div
                        key={rf.path}
                        className="recent-file-row"
                        title={rf.path}
                        onClick={() => {
                          onClose();
                          void onOpenPath(rf.path);
                        }}
                      >
                        <div className="recent-file-main">
                          <span
                            className="recent-file-name"
                            style={{ display: "inline-flex", alignItems: "center", gap: 6 }}
                          >
                            {isMd ? (
                              <span className="doc-kind-badge md">MD</span>
                            ) : (
                              <span className="doc-kind-badge pdf">PDF</span>
                            )}
                            <span>{rf.name}</span>
                          </span>
                          <span className="recent-file-path">{rf.path}</span>
                        </div>
                        <span className="recent-file-meta">
                          {rf.size_bytes > 0
                            ? `${Math.max(1, Math.round(rf.size_bytes / 1024))} KB`
                            : ""}
                        </span>
                      </div>
                    );
                  })}
                </div>
              ) : (
                <div className="recent-empty">{t.backstageNoRecent}</div>
              )}
            </>
          )}

          {section === "create" && (
            <>
              <h3 className="backstage-section-title">{t.bsCreate}</h3>
              <div className="backstage-variant-grid">
                <button
                  type="button"
                  className="backstage-variant-card"
                  onClick={() => {
                    onClose();
                    void onNewBlank();
                  }}
                >
                  <FilePlus2 size={20} />
                  <div className="backstage-browse-title">{t.bsCreateA4P}</div>
                  <div className="backstage-browse-sub">{t.bsCreateA4PDesc}</div>
                </button>

                {onNewMarkdown && (
                  <button
                    type="button"
                    className="backstage-variant-card"
                    onClick={() => {
                      onClose();
                      void onNewMarkdown();
                    }}
                  >
                    <img src="/md-icon.png" alt="MD" style={{ width: 22, height: 22, objectFit: "contain" }} />
                    <div className="backstage-browse-title">{t.bsCreateMd}</div>
                    <div className="backstage-browse-sub">{t.bsCreateMdDesc}</div>
                  </button>
                )}

                <button
                  type="button"
                  className="backstage-variant-card"
                  onClick={() => {
                    onClose();
                    onOpenModal("merge");
                  }}
                >
                  <Layers size={20} />
                  <div className="backstage-browse-title">{t.bsCreateMerge}</div>
                  <div className="backstage-browse-sub">{t.bsCreateMergeDesc}</div>
                </button>

                <button
                  type="button"
                  data-tool="backstage-create-combine-pages"
                  className="backstage-variant-card"
                  onClick={() => {
                    onClose();
                    onOpenModal("combine_pages");
                  }}
                >
                  <CopyPlus size={20} />
                  <div className="backstage-browse-title">{t.combinePagesBtn}</div>
                  <div className="backstage-browse-sub">{t.combinePagesCreateDesc}</div>
                </button>

                <button
                  type="button"
                  data-tool="backstage-create-photo-scan"
                  className="backstage-variant-card"
                  onClick={() => {
                    onClose();
                    onOpenModal("photo_scan");
                  }}
                >
                  <Camera size={20} />
                  <div className="backstage-browse-title">{t.photoScanBtn}</div>
                  <div className="backstage-browse-sub">{t.photoScanCreateDesc}</div>
                </button>
              </div>
            </>
          )}

          {section === "save_as" && doc && (
            <>
              <h3 className="backstage-section-title">{t.bsSaveVariantTitle}</h3>

              <div className="inspector-stat-pill">
                <strong>{doc.file_name}</strong> · {doc.page_count} {t.pageWord}
              </div>

              <div className="backstage-variant-grid">
                <button
                  type="button"
                  data-variant="standard"
                  className={`backstage-variant-card ${saveVariant === "standard" ? "active" : ""}`}
                  onClick={() => setSaveVariant("standard")}
                >
                  <SaveAll size={18} />
                  <div className="backstage-browse-title">{t.bsSaveStd}</div>
                  <div className="backstage-browse-sub">{t.bsSaveStdDesc}</div>
                </button>

                <button
                  type="button"
                  data-variant="flattened"
                  className={`backstage-variant-card ${saveVariant === "flattened" ? "active" : ""}`}
                  onClick={() => setSaveVariant("flattened")}
                >
                  <Layers size={18} />
                  <div className="backstage-browse-title">{t.bsSaveFlat}</div>
                  <div className="backstage-browse-sub">{t.bsSaveFlatDesc}</div>
                </button>

                <button
                  type="button"
                  data-variant="compressed"
                  className={`backstage-variant-card ${saveVariant === "compressed" ? "active" : ""}`}
                  onClick={() => setSaveVariant("compressed")}
                >
                  <FileArchive size={18} />
                  <div className="backstage-browse-title">{t.bsSaveComp}</div>
                  <div className="backstage-browse-sub">{t.bsSaveCompDesc}</div>
                </button>

                <button
                  type="button"
                  data-variant="encrypted"
                  className={`backstage-variant-card ${saveVariant === "encrypted" ? "active" : ""}`}
                  onClick={() => setSaveVariant("encrypted")}
                >
                  <Lock size={18} />
                  <div className="backstage-browse-title">{t.bsSaveEnc}</div>
                  <div className="backstage-browse-sub">{t.bsSaveEncDesc}</div>
                </button>
              </div>

              {saveVariant === "compressed" && (
                <div className="field-row">
                  <label>{t.compressPresetLabel}</label>
                  <select
                    value={saveCompPreset}
                    onChange={(e) => setSaveCompPreset(e.target.value as CompressPreset)}
                  >
                    <option value="high">{t.compressHigh}</option>
                    <option value="balanced">{t.compressBalanced}</option>
                    <option value="strong">{t.compressStrong}</option>
                  </select>
                </div>
              )}

              {saveVariant === "encrypted" && (
                <div className="floating-row">
                  <div className="field-row" style={{ flex: 1 }}>
                    <label>{t.securityNewPwLabel}</label>
                    <input
                      type="password"
                      className="input"
                      value={encPassword}
                      onChange={(e) => setEncPassword(e.target.value)}
                    />
                  </div>
                  <div className="field-row" style={{ flex: 1 }}>
                    <label>{t.securityConfirmPwLabel}</label>
                    <input
                      type="password"
                      className="input"
                      value={encConfirm}
                      onChange={(e) => setEncConfirm(e.target.value)}
                    />
                  </div>
                </div>
              )}

              <div>
                <button
                  type="button"
                  className="primary-btn"
                  data-tool="backstage-save-variant"
                  disabled={busy}
                  onClick={() => void handleExecuteSaveVariant()}
                >
                  <SaveAll size={15} />
                  <span>{t.bsChooseLocation}</span>
                </button>
              </div>

              {recentFolders.length > 0 && (
                <>
                  <div className="backstage-recent-head">{t.bsRecentFolders}</div>
                  <div className="recent-files-list">
                    {recentFolders.map((dir) => (
                      <div
                        key={dir}
                        className="recent-file-row"
                        onClick={() => void handleExecuteSaveVariant(dir)}
                      >
                        <div
                          className="recent-file-main"
                          style={{ flexDirection: "row", alignItems: "center", gap: 8 }}
                        >
                          <Folder size={14} />
                          <span className="recent-file-path">{dir}</span>
                        </div>
                      </div>
                    ))}
                  </div>
                </>
              )}
            </>
          )}

          {section === "export" && doc && (
            <>
              <h3 className="backstage-section-title">{t.exportBtn}</h3>
              <div className="backstage-split-pane">
                <div className="backstage-subnav">
                  <button
                    type="button"
                    className={`backstage-item ${exportSub === "image" ? "active" : ""}`}
                    onClick={() => setExportSub("image")}
                  >
                    <ImageIcon size={15} />
                    <span>{t.bsExportToImage}</span>
                  </button>
                  <button
                    type="button"
                    className={`backstage-item ${exportSub === "text" ? "active" : ""}`}
                    onClick={() => setExportSub("text")}
                  >
                    <FileText size={15} />
                    <span>{t.bsExportToText}</span>
                  </button>
                </div>

                <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                  {exportSub === "image" ? (
                    <>
                      <div className="field-row">
                        <label>{t.exportFormatLabel}</label>
                        <select
                          value={exportImgFmt}
                          onChange={(e) => setExportImgFmt(e.target.value as "png" | "jpg")}
                        >
                          <option value="png">{t.exportPng}</option>
                          <option value="jpg">{t.exportJpg}</option>
                        </select>
                      </div>
                      <div className="field-row">
                        <label>{t.exportDpiLabel}</label>
                        <select
                          value={exportDpi}
                          onChange={(e) => setExportDpi(Number(e.target.value))}
                        >
                          <option value={150}>150 DPI</option>
                          <option value={200}>200 DPI</option>
                          <option value={300}>300 DPI</option>
                        </select>
                      </div>
                    </>
                  ) : (
                    <div className="inspector-stat-pill">{t.exportTxt}</div>
                  )}

                  <div className="field-row">
                    <label>{t.applyScope}</label>
                    <select
                      value={exportScopeAll ? "all" : "current"}
                      onChange={(e) => setExportScopeAll(e.target.value === "all")}
                    >
                      <option value="all">{t.scopeAllPages(doc.page_count)}</option>
                      <option value="current">{t.scopeCurrentPage(currentPage + 1)}</option>
                    </select>
                  </div>

                  <div>
                    <button
                      type="button"
                      className="primary-btn"
                      data-tool="backstage-export-run"
                      disabled={busy}
                      onClick={() => void handleExecuteExport()}
                    >
                      <FileOutput size={15} />
                      <span>{t.exportNowBtn}</span>
                    </button>
                  </div>
                </div>
              </div>
            </>
          )}

          {section === "optimize" && doc && (
            <>
              <h3 className="backstage-section-title">{t.bsOptimize}</h3>
              <CompressPanel lang={lang} variant="backstage" ctrl={compressCtrl} />
              <div style={{ display: "flex", gap: 8, marginTop: 12 }}>
                <button
                  type="button"
                  className="primary-btn"
                  data-tool="backstage-optimize-run"
                  disabled={busy || compressCtrl.running}
                  onClick={() => void handleExecuteOptimize()}
                >
                  <FileArchive size={15} />
                  <span>{compressCtrl.running ? t.applying : t.compressNowBtn}</span>
                </button>
                {compressCtrl.running && (
                  <button
                    type="button"
                    className="secondary-btn"
                    onClick={() => void compressCtrl.cancelCompress()}
                  >
                    {t.cancel}
                  </button>
                )}
              </div>
            </>
          )}

          {section === "update" && (
            <UpdatePanel
              lang={lang}
              updates={updates}
              onInstall={() => {
                onClose();
                if (updates.info?.mode === "service") {
                  void updates.install();
                } else {
                  updates.setConfirming(true);
                }
              }}
            />
          )}

          {section === "explorer" && (
            <>
              <h3 className="backstage-section-title">{t.bsDefaultPdfTitle}</h3>
              <div className="explorer-preview-card" style={{ marginBottom: 16 }}>
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
                  <div className="backstage-browse-title">{t.bsDefaultPdfTitle}</div>
                  {defaultPdfStatus && (
                    <span
                      data-tool="default-pdf-badge"
                      className={`sig-status-badge ${
                        defaultPdfStatus.is_default ? "valid" : "invalid"
                      }`}
                    >
                      {defaultPdfStatus.is_default
                        ? t.bsDefaultPdfActiveBadge
                        : t.bsDefaultPdfInactiveBadge}
                    </span>
                  )}
                </div>

                <div className="backstage-browse-sub">{t.bsDefaultPdfDesc}</div>

                {defaultPdfStatus?.current_prog_id && (
                  <div
                    className="inspector-stat-pill"
                    style={{ wordBreak: "break-all", fontSize: 11.5 }}
                  >
                    {t.bsDefaultPdfCurrentLabel(defaultPdfStatus.current_prog_id)}
                  </div>
                )}

                <div>
                  <button
                    type="button"
                    className={defaultPdfStatus?.is_default ? "secondary-btn" : "primary-btn"}
                    data-tool="set-default-pdf-btn"
                    disabled={busy}
                    onClick={async () => {
                      if (busy) return;
                      setBusy(true);
                      try {
                        const next = await pdfApi.setDefaultPdfApp(true);
                        setDefaultPdfStatus(next);
                        onNotify(
                          next.is_default
                            ? t.toastDefaultPdfSet
                            : t.toastDefaultPdfSettingsOpened
                        );
                      } catch (err) {
                        onNotify(t.errGeneric(String(err)));
                      } finally {
                        setBusy(false);
                      }
                    }}
                  >
                    <FileText size={15} />
                    <span>
                      {defaultPdfStatus?.is_default
                        ? t.bsDefaultPdfReapplyBtn
                        : t.bsDefaultPdfSetBtn}
                    </span>
                  </button>
                </div>
              </div>

              <h3 className="backstage-section-title">{t.bsExplorerTitle}</h3>
              <div className="explorer-preview-card">
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
                  <div className="backstage-browse-title">{t.bsExplorerTitle}</div>
                  {explorerStatus && (
                    <span
                      className={`sig-status-badge ${
                        explorerStatus.registered ? "valid" : "invalid"
                      }`}
                    >
                      {explorerStatus.registered
                        ? t.bsExplorerActiveBadge
                        : t.bsExplorerInactiveBadge}
                    </span>
                  )}
                </div>

                <div className="backstage-browse-sub">{t.bsExplorerDesc}</div>

                {explorerStatus?.dll_path && (
                  <div
                    className="inspector-stat-pill"
                    style={{ wordBreak: "break-all", fontSize: 11.5 }}
                  >
                    {explorerStatus.dll_path}
                  </div>
                )}

                <div>
                  <button
                    type="button"
                    className={explorerStatus?.registered ? "secondary-btn" : "primary-btn"}
                    data-tool="toggle-explorer-preview"
                    disabled={busy || !explorerStatus}
                    onClick={async () => {
                      if (!explorerStatus || busy) return;
                      setBusy(true);
                      try {
                        const next = await pdfApi.setShellPreviewRegistered(
                          !explorerStatus.registered
                        );
                        setExplorerStatus(next);
                        onNotify(t.toastExplorerUpdated(next.registered));
                      } catch (err) {
                        onNotify(t.errGeneric(String(err)));
                      } finally {
                        setBusy(false);
                      }
                    }}
                  >
                    <Monitor size={15} />
                    <span>
                      {explorerStatus?.registered ? t.bsExplorerDisable : t.bsExplorerEnable}
                    </span>
                  </button>
                </div>
              </div>
            </>
          )}
        </div>
      </div>
    </div>
  );
};
