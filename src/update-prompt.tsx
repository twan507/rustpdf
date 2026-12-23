import React, { useCallback, useEffect, useRef, useState } from "react";
import ReactDOM from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import { strings, type Lang } from "./i18n/vi";

const DOWNLOAD_PAGE_URL = "https://rustpdf.twan.io.vn/";

interface PromptInfo {
  current: string;
  version: string | null;
  mode: "service" | "self";
  installed: boolean;
  busy: boolean;
  in_app: boolean;
  lang: string;
  theme: string;
  error: string | null;
}

type PromptPhase =
  | { kind: "loading" }
  | { kind: "offer"; version: string }
  | { kind: "busy"; version: string }
  | { kind: "done"; version: string }
  | { kind: "error"; code: string };

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

const UpdatePromptApp: React.FC = () => {
  const [info, setInfo] = useState<PromptInfo | null>(null);
  const [phase, setPhase] = useState<PromptPhase>({ kind: "loading" });
  const mountedRef = useRef(true);

  const lang: Lang = info?.lang === "vi" ? "vi" : "en";
  const t = strings[lang];

  const closeWindow = useCallback(() => {
    void invoke("prompt_close").catch(() => {});
  }, []);

  const followInAppInstall = useCallback(
    async (initialBusy: boolean) => {
      let started = initialBusy;
      for (let i = 0; i < 1500; i += 1) {
        await sleep(400);
        if (!mountedRef.current) return;
        const cur = await invoke<PromptInfo>("prompt_info").catch(() => null);
        if (!cur) return;
        if (cur.version) {
          const nextVersion = cur.version;
          setPhase((prev) =>
            prev.kind === "busy" && prev.version !== nextVersion
              ? { kind: "busy", version: nextVersion }
              : prev
          );
        }
        started = started || cur.busy;
        if (cur.installed) {
          closeWindow();
          return;
        }
        if (cur.error) {
          setPhase({ kind: "error", code: cur.error });
          return;
        }
        if (started && !cur.busy) {
          setPhase({ kind: "error", code: "install" });
          return;
        }
        if (!started && i > 12) {
          setPhase({ kind: "error", code: "service" });
          return;
        }
      }
      closeWindow();
    },
    [closeWindow]
  );

  useEffect(() => {
    mountedRef.current = true;
    void (async () => {
      try {
        const fetched = await invoke<PromptInfo>("prompt_info");
        if (!mountedRef.current) return;
        const nextTheme = fetched.theme === "dark" ? "dark" : "light";
        const nextLang: Lang = fetched.lang === "vi" ? "vi" : "en";
        document.documentElement.setAttribute("data-theme", nextTheme);
        document.documentElement.style.colorScheme = nextTheme;
        document.documentElement.lang = nextLang;
        setInfo(fetched);
        if (!fetched.version) {
          closeWindow();
          return;
        }
        if (fetched.busy) {
          setPhase({ kind: "busy", version: fetched.version });
          if (fetched.in_app) {
            void followInAppInstall(true);
          }
        } else {
          setPhase({ kind: "offer", version: fetched.version });
        }
      } catch {
        closeWindow();
      }
    })();
    return () => {
      mountedRef.current = false;
    };
  }, [closeWindow, followInAppInstall]);

  // Poll for a newer ready version while installing standalone (`in_app === false`).
  useEffect(() => {
    if (!info || info.in_app || phase.kind !== "busy") return;
    let active = true;
    void (async () => {
      while (active && mountedRef.current) {
        await sleep(400);
        if (!active || !mountedRef.current) return;
        const cur = await invoke<PromptInfo>("prompt_info").catch(() => null);
        if (!active || !mountedRef.current || !cur?.version) continue;
        const nextVersion = cur.version;
        setPhase((prev) =>
          prev.kind === "busy" && prev.version !== nextVersion
            ? { kind: "busy", version: nextVersion }
            : prev
        );
      }
    })();
    return () => {
      active = false;
    };
  }, [info, phase.kind]);

  // The window stays hidden until the text and the logo are drawn
  const drawn = phase.kind !== "loading";
  useEffect(() => {
    if (!drawn) return;
    const logo = document.querySelector<HTMLImageElement>(".prompt-logo");
    void Promise.race([logo?.decode().catch(() => {}), sleep(300)]).then(() =>
      invoke("prompt_ready").catch(() => {})
    );
  }, [drawn]);

  const handleLater = () => {
    void invoke("prompt_later").catch(() => closeWindow());
  };

  const handleUpdate = async () => {
    if (!info || phase.kind !== "offer") return;
    const version = phase.version;
    setPhase({ kind: "busy", version });
    try {
      const installedVersion = await invoke<string | null>("prompt_update");
      if (!mountedRef.current) return;
      if (info.in_app) {
        if (info.mode === "self") {
          closeWindow();
          return;
        }
        await followInAppInstall(false);
      } else {
        setPhase({ kind: "done", version: installedVersion || version });
      }
    } catch (err) {
      if (!mountedRef.current) return;
      setPhase({ kind: "error", code: String(err || "install") });
    }
  };

  const handleOpenApp = () => {
    void invoke("prompt_open_app").catch((err) => {
      if (mountedRef.current) {
        setPhase({ kind: "error", code: String(err || "install") });
      }
    });
  };

  const handleOpenDownloadPage = (e: React.MouseEvent<HTMLAnchorElement>) => {
    e.preventDefault();
    void invoke("open_external_url", { url: DOWNLOAD_PAGE_URL }).catch(() => {});
  };

  if (!info || phase.kind === "loading") {
    return <main className="prompt" data-tauri-drag-region />;
  }

  let title = "";
  let body = "";
  let showProgress = false;
  let showLink = false;

  if (phase.kind === "offer") {
    title = t.promptNewTitle(phase.version);
    body = t.promptCurrentDesc(info.current);
  } else if (phase.kind === "busy") {
    title = t.updateInstalling(phase.version);
    body = info.in_app ? t.promptBusyInApp : t.promptBusyStandalone;
    showProgress = true;
  } else if (phase.kind === "done") {
    title = t.promptDoneTitle(phase.version);
    body = t.promptDoneDesc;
  } else {
    title = t.promptFailedTitle;
    showLink = true;
  }

  return (
    <main className="prompt" data-tauri-drag-region>
      <div className="prompt-main" data-tauri-drag-region>
        <img className="prompt-logo" src="/logo.png" alt="" />
        <div className="prompt-body" role="status" aria-live="polite" data-tauri-drag-region>
          <h1 className="prompt-title" data-tool="prompt-title" data-tauri-drag-region>
            {title}
          </h1>
          {body && (
            <p className="prompt-text" data-tool="prompt-text" data-tauri-drag-region>
              {body}
            </p>
          )}
          {showLink && (
            <a
              href={DOWNLOAD_PAGE_URL}
              className="prompt-link"
              data-tool="prompt-download-link"
              onClick={handleOpenDownloadPage}
            >
              {t.updateDownloadLink}
            </a>
          )}
          {showProgress && (
            <span
              className="prompt-progress"
              data-tool="prompt-progress"
              aria-hidden="true"
            />
          )}
        </div>
      </div>

      <div className="prompt-actions">
        {phase.kind === "offer" && (
          <>
            <button
              type="button"
              className="btn btn-secondary"
              data-tool="prompt-later"
              onClick={handleLater}
            >
              {t.promptLater}
            </button>
            <button
              type="button"
              className="btn btn-primary"
              data-tool="prompt-update"
              onClick={() => void handleUpdate()}
            >
              {t.updateNow}
            </button>
          </>
        )}
        {phase.kind === "done" && (
          <>
            <button
              type="button"
              className="btn btn-secondary"
              data-tool="prompt-close"
              onClick={closeWindow}
            >
              {t.close}
            </button>
            <button
              type="button"
              className="btn btn-primary"
              data-tool="prompt-open-app"
              onClick={handleOpenApp}
            >
              {t.promptOpenApp}
            </button>
          </>
        )}
        {phase.kind === "error" && (
          <button
            type="button"
            className="btn btn-primary"
            data-tool="prompt-close"
            onClick={closeWindow}
          >
            {t.close}
          </button>
        )}
      </div>
    </main>
  );
};

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <UpdatePromptApp />
  </React.StrictMode>
);
