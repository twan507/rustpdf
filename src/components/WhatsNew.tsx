import React, { useState } from "react";
import { ArrowLeft, ChevronDown, ChevronRight } from "lucide-react";
import { strings, type Lang } from "../i18n/vi";
import { RELEASE_NOTES, type NoteKind } from "../release-notes";

const KINDS: NoteKind[] = ["new", "better", "fixed"];

/** File > Updates > What's new: the published versions and what changed in each, newest first. */
export const WhatsNew: React.FC<{ lang: Lang; currentVersion: string; onBack: () => void }> = ({
  lang,
  currentVersion,
  onBack,
}) => {
  const t = strings[lang];
  const headings: Record<NoteKind, string> = {
    new: t.whatsNewNew,
    better: t.whatsNewBetter,
    fixed: t.whatsNewFixed,
  };
  const [open, setOpen] = useState<string[]>([RELEASE_NOTES[0].version]);
  const toggle = (version: string) =>
    setOpen((cur) => (cur.includes(version) ? cur.filter((v) => v !== version) : [...cur, version]));

  return (
    <>
      <div className="whats-new-head">
        <button
          type="button"
          className="icon-btn"
          data-tool="whats-new-back"
          title={t.whatsNewBack}
          aria-label={t.whatsNewBack}
          onClick={onBack}
        >
          <ArrowLeft size={16} />
        </button>
        <h3 className="backstage-section-title">{t.whatsNewTitle}</h3>
      </div>
      <div className="whats-new-list" data-tool="whats-new">
        {RELEASE_NOTES.map(({ version, date, notes }) => {
          const isOpen = open.includes(version);
          return (
            <section key={version} className="whats-new-version">
              <button
                type="button"
                className="whats-new-toggle"
                data-version={version}
                aria-expanded={isOpen}
                onClick={() => toggle(version)}
              >
                <span className="whats-new-number">{version}</span>
                <span className="whats-new-date">{date.split("-").reverse().join("/")}</span>
                {version === currentVersion && <span className="sig-status-badge valid">{t.whatsNewCurrent}</span>}
                <span className="whats-new-chevron">
                  {isOpen ? <ChevronDown size={16} /> : <ChevronRight size={16} />}
                </span>
              </button>
              {isOpen && (
                <div className="whats-new-body">
                  {KINDS.map((kind) => {
                    const lines = notes[lang][kind];
                    return (
                      lines && (
                        <React.Fragment key={kind}>
                          <h4>{headings[kind]}</h4>
                          <ul>
                            {lines.map((line) => (
                              <li key={line}>{line}</li>
                            ))}
                          </ul>
                        </React.Fragment>
                      )
                    );
                  })}
                </div>
              )}
            </section>
          );
        })}
      </div>
    </>
  );
};
