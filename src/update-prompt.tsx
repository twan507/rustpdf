import React, { useCallback, useEffect, useRef, useState } from "react";
import ReactDOM from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import { strings, type Lang } from "./i18n/vi";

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
  | { kind: "error"; code: string }
  | { kind: "noopen" };

const APP_THEME_VARS = {
  "--mau": "#cf4322",
  "--mau-dam": "#9c3115",
} as React.CSSProperties;

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

const UpdatePromptApp: React.FC = () => {
  const [info, setInfo] = useState<PromptInfo | null>(null);
  const [phase, setPhase] = useState<PromptPhase>({ kind: "loading" });
  const mountedRef = useRef(true);

  const lang: Lang = info?.lang === "vi" ? "vi" : "en";
  const t = strings[lang];
  const nen = info?.theme === "dark" ? "toi" : "sang";

  const closeWindow = useCallback(() => {
    void invoke("prompt_close").catch(() => {});
  }, []);

  const handleLater = useCallback(() => {
    void invoke("prompt_later").catch(() => closeWindow());
  }, [closeWindow]);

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

  // Escape acts like the left button (or the single button); disabled while installing.
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (phase.kind === "offer") {
        e.preventDefault();
        handleLater();
      } else if (phase.kind === "done" || phase.kind === "error" || phase.kind === "noopen") {
        e.preventDefault();
        closeWindow();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [phase.kind, handleLater, closeWindow]);

  // The window stays hidden until the text and the logo are drawn.
  const drawn = phase.kind !== "loading";
  useEffect(() => {
    if (!drawn) return;
    const logo = document.querySelector<HTMLImageElement>(".cn-app img");
    void Promise.race([logo?.decode().catch(() => {}), sleep(300)]).then(() =>
      invoke("prompt_ready").catch(() => {})
    );
  }, [drawn]);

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
    void invoke("prompt_open_app").catch(() => {
      if (mountedRef.current) {
        setPhase({ kind: "noopen" });
      }
    });
  };

  if (!info || phase.kind === "loading") {
    return <main className="cn" data-nen={nen} style={APP_THEME_VARS} data-tauri-drag-region />;
  }

  let title = "";
  let body = "";
  let showProgress = false;

  if (phase.kind === "offer") {
    title = t.promptNewTitle(phase.version);
    body = t.promptCurrentDesc(info.current);
  } else if (phase.kind === "busy") {
    title = t.updateInstalling(phase.version);
    body = t.promptBusyDesc;
    showProgress = true;
  } else if (phase.kind === "done") {
    title = t.promptDoneTitle(phase.version);
  } else if (phase.kind === "noopen") {
    title = t.promptNoOpenTitle;
    body = t.promptNoOpenDesc;
  } else {
    title = t.promptFailedTitle;
  }

  return (
    <main className="cn" data-nen={nen} style={APP_THEME_VARS} data-tauri-drag-region>
      <div className="cn-app" data-tauri-drag-region>
        <img src="/rustpdf.png" alt="" draggable={false} data-tauri-drag-region />
        <span data-tauri-drag-region>RustPDF</span>
      </div>
      <div className="cn-giua" role="status" aria-live="polite" data-tauri-drag-region>
        <h1 data-tool="prompt-title" data-tauri-drag-region>
          {title}
        </h1>
        {body && (
          <p data-tool="prompt-text" data-tauri-drag-region>
            {body}
          </p>
        )}
      </div>
      <div className="cn-duoi" data-tauri-drag-region>
        {showProgress ? (
          <div
            className="cn-chay"
            data-tool="prompt-progress"
            aria-hidden="true"
            data-tauri-drag-region
          />
        ) : (
          <div className="cn-nut" data-tauri-drag-region>
            {phase.kind === "offer" && (
              <>
                <button type="button" data-tool="prompt-later" onClick={handleLater}>
                  {t.promptLater}
                </button>
                <button
                  type="button"
                  className="chinh"
                  data-tool="prompt-update"
                  onClick={() => void handleUpdate()}
                >
                  {t.updateNow}
                </button>
              </>
            )}
            {phase.kind === "done" && (
              <>
                <button type="button" data-tool="prompt-close" onClick={closeWindow}>
                  {t.close}
                </button>
                <button
                  type="button"
                  className="chinh"
                  data-tool="prompt-open-app"
                  onClick={handleOpenApp}
                >
                  {t.promptOpenApp}
                </button>
              </>
            )}
            {(phase.kind === "error" || phase.kind === "noopen") && (
              <button
                type="button"
                className="chinh"
                data-tool="prompt-close"
                onClick={closeWindow}
              >
                {t.close}
              </button>
            )}
          </div>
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
