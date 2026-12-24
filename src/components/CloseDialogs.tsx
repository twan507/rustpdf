import React, { useId, useState } from "react";
import { FileWarning, Files, X } from "lucide-react";
import { strings, type Lang } from "../i18n/vi";

const TAIL_CHARS = 16;
const LONGEST_TAIL = 24;

/** Where the always visible end of a long name starts: at a word if one begins close enough. */
function tailStart(chars: string[]): number {
  if (chars.length <= LONGEST_TAIL + TAIL_CHARS) return chars.length;
  for (let i = chars.length - TAIL_CHARS; i > chars.length - LONGEST_TAIL; i -= 1) {
    if (chars[i - 1] === " ") return i;
  }
  return chars.length - TAIL_CHARS;
}

/** One line per file: a long name loses its middle, so the start and the extension stay readable. */
const FileLine: React.FC<{ name: string }> = ({ name }) => {
  const chars = Array.from(name);
  const cut = tailStart(chars);
  const isMarkdown = /\.(md|markdown)$/i.test(name);
  return (
    <div className="choice-file" title={name}>
      <span className={`doc-kind-badge ${isMarkdown ? "md" : "pdf"}`}>{isMarkdown ? "MD" : "PDF"}</span>
      <span className="choice-file-name">
        <span className="choice-file-head">{chars.slice(0, cut).join("")}</span>
        <span className="choice-file-tail">{chars.slice(cut).join("")}</span>
      </span>
    </div>
  );
};

/** A short question with an icon, optional details and up to three answers, the usual one first. */
const ChoiceDialog: React.FC<{
  tool: string;
  icon: React.ReactNode;
  question: string;
  closeLabel: string;
  onClose: () => void;
  children?: React.ReactNode;
  actions: React.ReactNode;
}> = ({ tool, icon, question, closeLabel, onClose, children, actions }) => {
  const titleId = useId();
  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal-card choice-dialog"
        data-tool={tool}
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="choice-main">
          <span className="choice-icon" aria-hidden="true">
            {icon}
          </span>
          <div className="choice-content">
            <div className="choice-question" id={titleId}>
              {question}
            </div>
            {children}
          </div>
          <button type="button" className="choice-close" title={closeLabel} onClick={onClose}>
            <X size={16} />
          </button>
        </div>
        <div className="choice-foot">{actions}</div>
      </div>
    </div>
  );
};

/** Closing files with unsaved changes. There is no way to silence it: that would lose edits. */
export const UnsavedDialog: React.FC<{
  lang: Lang;
  names: string[];
  onSave: () => void;
  onDiscard: () => void;
  onCancel: () => void;
}> = ({ lang, names, onSave, onDiscard, onCancel }) => {
  const t = strings[lang];
  return (
    <ChoiceDialog
      tool="close-confirm-modal"
      icon={<FileWarning size={20} />}
      question={t.unsavedQuestion}
      closeLabel={t.cancel}
      onClose={onCancel}
      actions={
        <>
          <button type="button" className="primary-btn" data-tool="confirm-save" autoFocus onClick={onSave}>
            {names.length > 1 ? t.saveAllAndCloseBtn : t.saveAndCloseBtn}
          </button>
          <button
            type="button"
            className="secondary-btn choice-discard"
            data-tool="confirm-discard"
            onClick={onDiscard}
          >
            {t.discardChangesBtn}
          </button>
          <button type="button" className="secondary-btn" data-tool="confirm-cancel" onClick={onCancel}>
            {t.cancel}
          </button>
        </>
      }
    >
      <div className="choice-files">
        {names.map((n, i) => (
          <FileLine key={`${n}-${i}`} name={n} />
        ))}
      </div>
    </ChoiceDialog>
  );
};

/** Closing several tabs at once. `onCloseAll(true)` means: never ask this again. */
export const CloseTabsDialog: React.FC<{
  lang: Lang;
  count: number;
  onCloseAll: (always: boolean) => void;
  /** Only offered when the window itself is being closed. */
  onCloseCurrent?: () => void;
  onCancel: () => void;
}> = ({ lang, count, onCloseAll, onCloseCurrent, onCancel }) => {
  const t = strings[lang];
  const [always, setAlways] = useState(false);
  return (
    <ChoiceDialog
      tool="close-confirm-modal"
      icon={<Files size={20} />}
      question={t.multiCloseQuestion(count)}
      closeLabel={t.cancel}
      onClose={onCancel}
      actions={
        <>
          <button
            type="button"
            className="primary-btn"
            data-tool="confirm-close-all"
            autoFocus
            onClick={() => onCloseAll(always)}
          >
            {t.closeAllTabsBtn}
          </button>
          {onCloseCurrent && (
            <button
              type="button"
              className="secondary-btn"
              data-tool="confirm-close-current"
              disabled={always}
              onClick={onCloseCurrent}
            >
              {t.closeCurrentTabBtn}
            </button>
          )}
          <button type="button" className="secondary-btn" data-tool="confirm-cancel" onClick={onCancel}>
            {t.cancel}
          </button>
        </>
      }
    >
      <label className="choice-check">
        <input
          type="checkbox"
          data-tool="always-close-all-chk"
          checked={always}
          onChange={(e) => setAlways(e.target.checked)}
        />
        {t.alwaysCloseAllLabel}
      </label>
    </ChoiceDialog>
  );
};

/** Opening a file that is already open with unsaved changes. */
export const AlreadyOpenDialog: React.FC<{
  lang: Lang;
  name: string;
  onSwitch: () => void;
  onReload: () => void;
  onCancel: () => void;
}> = ({ lang, name, onSwitch, onReload, onCancel }) => {
  const t = strings[lang];
  return (
    <ChoiceDialog
      tool="dup-open-modal"
      icon={<FileWarning size={20} />}
      question={t.dupOpenTitle}
      closeLabel={t.cancel}
      onClose={onCancel}
      actions={
        <>
          <button type="button" className="primary-btn" data-tool="dup-switch" autoFocus onClick={onSwitch}>
            {t.dupSwitchBtn}
          </button>
          <button
            type="button"
            className="secondary-btn choice-discard"
            data-tool="dup-reload"
            onClick={onReload}
          >
            {t.dupReloadBtn}
          </button>
          <button type="button" className="secondary-btn" data-tool="confirm-cancel" onClick={onCancel}>
            {t.cancel}
          </button>
        </>
      }
    >
      <div className="choice-files">
        <FileLine name={name} />
      </div>
      <div className="choice-note">{t.dupOpenNote}</div>
    </ChoiceDialog>
  );
};
