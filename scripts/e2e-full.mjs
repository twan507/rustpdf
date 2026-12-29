import { spawn } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import zlib from "node:zlib";
import { QUIET_EDGE_FLAGS, cleanUpOldRuns, createProfile, removeProfile } from "./edge-profile.mjs";

function makeSolidPng(w, h, r = 240, g = 240, b = 240) {
  const crcTable = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
    crcTable[n] = c >>> 0;
  }
  const crc32 = (buf) => {
    let c = 0xffffffff;
    for (let i = 0; i < buf.length; i++) c = crcTable[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
    return (c ^ 0xffffffff) >>> 0;
  };
  const chunk = (type, data) => {
    const t = Buffer.from(type, "ascii");
    const len = Buffer.alloc(4);
    len.writeUInt32BE(data.length, 0);
    const body = Buffer.concat([t, data]);
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(body), 0);
    return Buffer.concat([len, body, crc]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8;
  ihdr[9] = 2;
  const row = Buffer.alloc(1 + w * 3);
  row[0] = 0;
  for (let x = 0; x < w; x++) {
    row[1 + x * 3] = r;
    row[2 + x * 3] = g;
    row[3 + x * 3] = b;
  }
  const raw = Buffer.concat(Array.from({ length: h }, () => row));
  const idat = zlib.deflateSync(raw);
  return Array.from(Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk("IHDR", ihdr),
    chunk("IDAT", idat),
    chunk("IEND", Buffer.alloc(0)),
  ]));
}
const PNG_PHOTO_THUMB_ARR = makeSolidPng(120, 160, 218, 218, 218);
const PNG_PHOTO_HIRES_ARR = makeSolidPng(320, 440, 232, 236, 244);
const PNG_PHOTO_PREVIEW_ARR = makeSolidPng(200, 320, 248, 248, 248);

const EDGE_EXE = "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

function getFreePort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.unref();
    srv.on("error", reject);
    srv.listen(0, "127.0.0.1", () => {
      const addr = srv.address();
      const port = typeof addr === "object" && addr ? addr.port : 0;
      srv.close((err) => (err ? reject(err) : resolve(port)));
    });
  });
}

async function isViteReady(url) {
  try {
    const res = await fetch(url);
    return res.ok;
  } catch {
    return false;
  }
}

async function main() {
  let viteProc = null;
  let edgeProc = null;
  let closeBrowser = async () => {};
  // With E2E_URL set, e2e-parallel.mjs has done this for all of its parts
  if (!process.env.E2E_URL) await cleanUpOldRuns();
  const userDataDir = createProfile();

  let cleaning = null;
  const cleanUp = () => (cleaning ??= (async () => {
    try { await closeBrowser(); } catch {}
    try { edgeProc?.kill("SIGKILL"); } catch {}
    try { viteProc?.kill("SIGKILL"); } catch {}
    await removeProfile(userDataDir);
  })());
  for (const signal of ["SIGINT", "SIGTERM", "SIGBREAK", "SIGHUP"]) {
    process.once(signal, () => cleanUp().then(() => process.exit(130)));
  }

  try {
    const vitePort = Number(process.env.E2E_PORT) || (await getFreePort());
    const cdpPort = Number(process.env.E2E_CDP_PORT) || (await getFreePort());
    const CDP_URL = `http://127.0.0.1:${cdpPort}`;
    const APP_URL = process.env.E2E_URL || `http://127.0.0.1:${vitePort}/`;

    if (!process.env.E2E_URL) viteProc = spawn(
      process.execPath,
      [
        path.join(process.cwd(), "node_modules", "vite", "bin", "vite.js"),
        "--port",
        String(vitePort),
        "--strictPort",
        "--host",
        "127.0.0.1",
      ],
      {
        cwd: process.cwd(),
        stdio: "ignore",
      }
    );
    for (let i = 0; i < 60; i++) {
      if (await isViteReady(APP_URL)) break;
      await sleep(250);
    }
    assert(await isViteReady(APP_URL), `Vite dev server did not become ready on :${vitePort}`);

    edgeProc = spawn(
      EDGE_EXE,
      [
        "--headless=new",
        "--disable-gpu",
        "--disable-smooth-scrolling",
        "--no-first-run",
        "--no-default-browser-check",
        ...QUIET_EDGE_FLAGS,
        `--remote-debugging-port=${cdpPort}`,
        `--user-data-dir=${userDataDir}`,
        "about:blank",
      ],
      { stdio: "ignore" }
    );

    let targets = null;
    for (let i = 0; i < 40; i++) {
      try {
        const res = await fetch(`${CDP_URL}/json`);
        if (res.ok) {
          const list = await res.json();
          if (list.some((t) => t.type === "page")) {
            targets = list;
            break;
          }
        }
      } catch {}
      await sleep(200);
    }
    assert(targets, "Headless Edge CDP did not start in time");
    const pageTarget = targets.find((t) => t.type === "page");

    const ws = new WebSocket(pageTarget.webSocketDebuggerUrl);
    await new Promise((res, rej) => {
      ws.addEventListener("open", res);
      ws.addEventListener("error", rej);
    });

    let nextId = 1;
    const pending = new Map();
    const exceptions = [];

    ws.addEventListener("message", (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.id && pending.has(msg.id)) {
        const { resolve, reject } = pending.get(msg.id);
        pending.delete(msg.id);
        if (msg.error) reject(new Error(msg.error.message));
        else resolve(msg.result);
      } else if (msg.method === "Runtime.exceptionThrown") {
        exceptions.push(msg.params.exceptionDetails?.text || "Unknown exception");
      }
    });

    const send = (method, params = {}) => {
      const id = nextId++;
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          pending.delete(id);
          reject(new Error(`CDP timeout on ${method} ${JSON.stringify(params)}`));
        }, 30000);
        // Headless Edge 159 sometimes stops drawing after a zoom, and every mouse event then waits 5 s
        // for a frame. Bringing the page to the front makes it draw again.
        const wake =
          method === "Input.dispatchMouseEvent"
            ? setTimeout(() => ws.send(JSON.stringify({ id: nextId++, method: "Page.bringToFront" })), 300)
            : undefined;
        pending.set(id, {
          resolve: (v) => { clearTimeout(timer); clearTimeout(wake); resolve(v); },
          reject: (e) => { clearTimeout(timer); clearTimeout(wake); reject(e); },
        });
        ws.send(JSON.stringify({ id, method, params }));
      });
    };

    // Edge hands over to another process at startup, so killing the spawned one leaves it running.
    closeBrowser = () => Promise.race([send("Browser.close"), sleep(3000)]);

    const evalJs = async (expression) => {
      const res = await send("Runtime.evaluate", {
        expression,
        awaitPromise: true,
        returnByValue: true,
      });
      if (res.exceptionDetails) {
        throw new Error("JS eval error: " + JSON.stringify(res.exceptionDetails));
      }
      return res.result?.value;
    };

    // For steps whose timing matters: returns once the page is drawing frames (see `wake` above).
    const ensureDrawing = async () => {
      for (let i = 0; i < 10; i++) {
        const frames = await evalJs(
          `new Promise((r) => { let n = 0; const f = () => { n++; requestAnimationFrame(f); }; requestAnimationFrame(f); setTimeout(() => r(n), 200); })`
        );
        if (frames >= 3) return;
        await send("Page.bringToFront");
      }
      throw new Error("The headless browser stopped drawing");
    };

    const mouseMove = (x, y, buttons = 0, modifiers = 0) =>
      send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y, buttons, modifiers });
    const mouseDown = (x, y, button = "left", buttons = 1, clickCount = 1, modifiers = 0) =>
      send("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button, buttons, clickCount, modifiers });
    const mouseUp = (x, y, button = "left", buttons = 0, clickCount = 1, modifiers = 0) =>
      send("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button, buttons, clickCount, modifiers });
    const mouseWheel = (x, y, deltaY, modifiers = 0) =>
      send("Input.dispatchMouseEvent", { type: "mouseWheel", x, y, deltaX: 0, deltaY, modifiers });
    const keyPress = async (key, code, modifiers = 0) => {
      await send("Input.dispatchKeyEvent", { type: "keyDown", key, code, modifiers });
      await send("Input.dispatchKeyEvent", { type: "keyUp", key, code, modifiers });
    };
    const shotDir = process.env.E2E_SCREENSHOT_DIR || "";
    // The right panel opens only on request, so suites that work in it ask for it first.
    const openRightPanel = async () => {
      if (await evalJs(`!!document.querySelector('.sidebar-right')`)) return;
      await evalJs(`document.querySelectorAll('.header-actions button')[1].click()`);
      await sleep(120);
    };
    const captureShot = async (filename, clip) => {
      if (!shotDir) return null;
      fs.mkdirSync(shotDir, { recursive: true });
      await evalJs(`document.activeElement?.blur?.()`);
      await sleep(60);
      const params = { format: "png", fromSurface: true };
      if (clip) params.clip = clip;
      const res = await send("Page.captureScreenshot", params);
      const outPath = path.join(shotDir, filename);
      fs.writeFileSync(outPath, Buffer.from(res.data, "base64"));
      console.log(`CAPTURED SCREENSHOT: ${outPath}`);
      return outPath;
    };

    await send("Page.enable");
    await send("Runtime.enable");
    await send("Emulation.setDeviceMetricsOverride", {
      width: 1360,
      height: 860,
      deviceScaleFactor: 1,
      mobile: false,
    });
    // E2E_CPU_THROTTLE=4 slows the page CPU 4x to reproduce timing failures seen on slower CI runners.
    if (Number(process.env.E2E_CPU_THROTTLE) > 1) {
      await send("Emulation.setCPUThrottlingRate", { rate: Number(process.env.E2E_CPU_THROTTLE) });
    }

    await send("Page.addScriptToEvaluateOnNewDocument", {
      source: `
        const PNG_1X1 = new Uint8Array([
          137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,1,0,0,0,1,8,6,0,0,0,31,21,196,137,
          0,0,0,13,73,68,65,84,120,156,99,248,255,255,63,0,5,254,2,254,167,53,129,132,0,0,0,0,73,69,78,68,174,66,96,130
        ]);
        const PNG_PHOTO_THUMB = new Uint8Array(${JSON.stringify(PNG_PHOTO_THUMB_ARR)});
        const PNG_PHOTO_HIRES = new Uint8Array(${JSON.stringify(PNG_PHOTO_HIRES_ARR)});
        const PNG_PHOTO_PREVIEW = new Uint8Array(${JSON.stringify(PNG_PHOTO_PREVIEW_ARR)});
        window.__E2E_HOLD_PHOTO_DISPLAY__ = false;
        window.__E2E_PHOTO_DISPLAY_WAITERS__ = [];
        window.__E2E_RELEASE_PHOTO_DISPLAY__ = () => {
          while (window.__E2E_PHOTO_DISPLAY_WAITERS__.length) {
            window.__E2E_PHOTO_DISPLAY_WAITERS__.shift()();
          }
        };
        window.__E2E_PHOTO_PREVIEW_FAIL__ = false;
        window.__E2E_CALLS__ = [];
        window.__E2E_START_PAGE_SEEN__ = false;
        new MutationObserver((_, watcher) => {
          if (!document.querySelector(".welcome-screen")) return;
          window.__E2E_START_PAGE_SEEN__ = true;
          watcher.disconnect();
        }).observe(document, { childList: true, subtree: true });
        window.__E2E_FAIL_ONCE__ = null;
        window.__E2E_FAIL_ALWAYS__ = null;
        window.__E2E_TWO_PARAS__ = false;
        window.__E2E_EXTRA_OBJS__ = false;
        window.__E2E_META_ENCRYPTED__ = false;
        window.__E2E_SCAN_PAGES__ = [
          { page_index: 0, width: 1200, height: 1600, dpi: 300, photo_like: false },
          { page_index: 1, width: 1200, height: 1600, dpi: 300, photo_like: true }
        ];
        window.__E2E_SCAN_STRAIGHTEN_SKIPPED__ = true;
        window.__E2E_BLANK_PAGES__ = [];
        window.__E2E_BLANK_PAGES_DELAY__ = 0;
        window.__NEXT_PICK_IMAGES__ = ["C:\\\\Temp\\\\photo_a.jpg", "C:\\\\Temp\\\\photo_b.jpg"];
        window.__E2E_PHOTO_ANALYZE__ = {};
        window.__E2E_PHOTO_CREATE_HOLD__ = false;
        window.__E2E_PHOTO_CREATE_FAIL__ = null;
        let photoCreateReject = null;
        let photoCreateResolve = null;
        const callbacks = new Map();
        const listeners = [];
        let callbackSeq = 0;
        window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
          unregisterListener: (event, id) => {
            const i = listeners.findIndex((l) => l.event === event && l.handler === id);
            if (i >= 0) listeners.splice(i, 1);
          }
        };
        window.__E2E_EMIT__ = (event, payload) => {
          for (const l of [...listeners]) if (l.event === event) callbacks.get(l.handler)?.({ event, id: l.handler, payload });
        };
        window.__E2E_UPDATE__ = { enabled: true, mode: "self", auto: true, reminders: true, current_version: "0.2.3", state: "up_to_date", new_version: null, error: null, due: false, quiet: false };
        window.__E2E_UPDATE_NEXT__ = {};
        window.__E2E_MACHINE_IDLE__ = false;
        window.__E2E_AUTO_INSTALL_DUE__ = false;
        window.__E2E_WINDOW_BUSY__ = false;
        window.__E2E_NOTICE_VERSION__ = null;
        const __origSetInterval = window.setInterval.bind(window);
        const __origSetTimeout = window.setTimeout.bind(window);
        window.__E2E_TIMER_SCALE__ = (() => {
          try {
            return Number(localStorage.getItem("__e2e_timer_scale__") || "1") || 1;
          } catch {
            return 1;
          }
        })();
        window.setInterval = (fn, ms, ...rest) => {
          const scale = window.__E2E_TIMER_SCALE__ || 1;
          const eff = scale > 1 && typeof ms === "number" && ms >= 4000 ? Math.max(20, Math.round(ms / scale)) : ms;
          return __origSetInterval(fn, eff, ...rest);
        };
        window.setTimeout = (fn, ms, ...rest) => {
          const scale = window.__E2E_TIMER_SCALE__ || 1;
          const eff = scale > 1 && typeof ms === "number" && ms >= 10000 ? Math.max(50, Math.round(ms / scale)) : ms;
          return __origSetTimeout(fn, eff, ...rest);
        };
        window.__NEXT_PICK_PDF__ = "C:\\\\Temp\\\\Sample_A.pdf";
        let docCounter = 0;
        let shellPreviewRegistered = false;
        let defaultPdfActive = false;
        const docs = new Map();

        function createDocState(id, name, filePath, pageCount) {
          const pages = Array.from({ length: pageCount }, (_, i) => ({
            index: i,
            width_pt: 595.28,
            height_pt: 841.89,
            rotation: 0
          }));
          const objectsByPage = {
            0: [
              {
                index: 0,
                obj_type: "text",
                norm_rect: { x: 0.14, y: 0.16, w: 0.30, h: 0.05 },
                pdf_bounds: [80, 680, 260, 720],
                fill_rgba: [27, 31, 39, 255],
                stroke_rgba: [0, 0, 0, 0],
                stroke_width: 0,
                text: "Hello RustPDF",
                font_name: "Arial",
                font_size: 14,
                matrix: [1, 0, 0, 1, 80, 680],
                rotation_deg: 0,
                opacity: 1,
                dash_pattern: [],
                line_cap: 0,
                line_join: 0
              },
              {
                index: 1,
                obj_type: "path",
                norm_rect: { x: 0.22, y: 0.36, w: 0.26, h: 0.12 },
                pdf_bounds: [130, 440, 285, 540],
                fill_rgba: [217, 74, 39, 255],
                stroke_rgba: [0, 0, 0, 255],
                stroke_width: 1.5,
                text: null,
                font_name: null,
                font_size: null,
                matrix: [1, 0, 0, 1, 0, 0],
                rotation_deg: 0,
                opacity: 1,
                dash_pattern: [],
                line_cap: 0,
                line_join: 0
              }
            ]
          };
          if (window.__E2E_EXTRA_OBJS__) {
            objectsByPage[0].push(
              {
                index: 2,
                obj_type: "image",
                norm_rect: { x: 0.54, y: 0.16, w: 0.22, h: 0.14 },
                pdf_bounds: [320, 600, 450, 720],
                fill_rgba: [0, 0, 0, 0],
                stroke_rgba: [0, 0, 0, 0],
                stroke_width: 0,
                text: null,
                font_name: null,
                font_size: null,
                matrix: [1, 0, 0, 1, 0, 0],
                rotation_deg: 0,
                opacity: 1,
                dash_pattern: [],
                line_cap: 0,
                line_join: 0
              },
              {
                index: 3,
                obj_type: "form",
                norm_rect: { x: 0.54, y: 0.36, w: 0.22, h: 0.12 },
                pdf_bounds: [320, 440, 450, 540],
                fill_rgba: [0, 0, 0, 0],
                stroke_rgba: [0, 0, 0, 0],
                stroke_width: 0,
                text: null,
                font_name: null,
                font_size: null,
                matrix: [1, 0, 0, 1, 0, 0],
                rotation_deg: 0,
                opacity: 1,
                dash_pattern: [],
                line_cap: 0,
                line_join: 0
              }
            );
          }
          const st = {
            doc_id: id,
            file_name: name,
            file_path: filePath,
            pages,
            objectsByPage,
            dirty: false,
            undoCount: 0,
            redoCount: 0,
            revision: 1,
            is_encrypted: false
          };
          docs.set(id, st);
          return st;
        }

        function toDocInfo(st) {
          return {
            doc_id: st.doc_id,
            file_name: st.file_name,
            file_path: st.file_path,
            page_count: st.pages.length,
            pages: st.pages.map(p => ({ ...p })),
            dirty: st.dirty,
            can_undo: st.undoCount > 0,
            can_redo: st.redoCount > 0,
            revision: st.revision,
            is_encrypted: !!st.is_encrypted
          };
        }

        function mutate(st) {
          st.dirty = true;
          st.undoCount += 1;
          st.redoCount = 0;
          st.revision += 1;
        }

        window.__TAURI_INTERNALS__ = {
          metadata: { currentWebview: { label: "main" }, currentWindow: { label: "main" } },
          transformCallback: (cb) => {
            const id = ++callbackSeq;
            callbacks.set(id, cb);
            return id;
          },
          invoke: async (cmd, args = {}) => {
            window.__E2E_CALLS__.push({ cmd, args });

            if (window.__E2E_FAIL_ALWAYS__ && window.__E2E_FAIL_ALWAYS__.cmd === cmd) {
              throw window.__E2E_FAIL_ALWAYS__.error || "Simulated failure";
            }
            if (window.__E2E_FAIL_ONCE__ && window.__E2E_FAIL_ONCE__.cmd === cmd) {
              const errMsg = window.__E2E_FAIL_ONCE__.error || "Simulated failure";
              window.__E2E_FAIL_ONCE__ = null;
              throw errMsg;
            }

            if (window.__E2E_HOLD_CMD__ && window.__E2E_HOLD_CMD__ === cmd) {
              window.__E2E_HOLD_CMD__ = null;
              await new Promise((resolve) => {
                window.__E2E_RELEASE_CMD__ = resolve;
              });
              window.__E2E_RELEASE_CMD__ = null;
            }

            if (cmd === "plugin:event|listen") {
              listeners.push({ event: args.event, handler: args.handler });
              return args.handler;
            }
            if (cmd === "plugin:event|unlisten") return 0;
            if (cmd === "get_update_info") return { ...window.__E2E_UPDATE__ };
            if (cmd === "check_for_update") {
              window.__E2E_UPDATE__ = { ...window.__E2E_UPDATE__, ...window.__E2E_UPDATE_NEXT__ };
              return { ...window.__E2E_UPDATE__ };
            }
            if (cmd === "install_update") {
              if (window.__E2E_INSTALL_ERROR__) throw window.__E2E_INSTALL_ERROR__;
              return null;
            }
            if (cmd === "set_auto_update") {
              window.__E2E_UPDATE__ = { ...window.__E2E_UPDATE__, auto: !!args.on };
              return { ...window.__E2E_UPDATE__ };
            }
            if (cmd === "set_update_reminders") {
              window.__E2E_UPDATE__ = { ...window.__E2E_UPDATE__, reminders: !!args.on };
              return { ...window.__E2E_UPDATE__ };
            }
            if (cmd === "set_window_busy") {
              window.__E2E_WINDOW_BUSY__ = !!args.busy;
              return null;
            }
            if (cmd === "get_machine_idle") return !!window.__E2E_MACHINE_IDLE__;
            if (cmd === "get_auto_install_due") return !!window.__E2E_AUTO_INSTALL_DUE__;
            if (cmd === "take_update_notice") {
              let ver = window.__E2E_NOTICE_VERSION__;
              if (!ver) {
                try {
                  const raw = localStorage.getItem("__e2e_notice_version__");
                  if (raw) {
                    localStorage.removeItem("__e2e_notice_version__");
                    ver = raw;
                  }
                } catch {}
              } else {
                window.__E2E_NOTICE_VERSION__ = null;
              }
              return ver || null;
            }
            if (cmd === "open_external_url") return null;
            if (cmd === "get_resume_tabs") {
              try {
                const raw = localStorage.getItem("__e2e_resume_tabs__");
                if (raw) {
                  localStorage.removeItem("__e2e_resume_tabs__");
                  return JSON.parse(raw);
                }
              } catch {}
              return null;
            }
            if (cmd === "window_ready") return null;
            if (cmd === "switch_to_new_version") {
              if (window.__E2E_SWITCH_ERROR__) throw window.__E2E_SWITCH_ERROR__;
              return null;
            }
            if (cmd === "prompt_info") {
              let cfg = {
                current: "0.2.3",
                version: "9.8.7",
                mode: "service",
                installed: false,
                busy: false,
                in_app: false,
                lang: "en",
                theme: "light",
                error: null
              };
              try {
                const raw = localStorage.getItem("__e2e_prompt_cfg__");
                if (raw) cfg = { ...cfg, ...JSON.parse(raw) };
              } catch {}
              return cfg;
            }
            if (cmd === "prompt_later") return null;
            if (cmd === "prompt_ready") {
              window.__E2E_READY_TITLE__ = document.querySelector('[data-tool="prompt-title"]')?.innerText || "";
              return null;
            }
            if (cmd === "prompt_close") return null;
            if (cmd === "prompt_open_app") {
              let cfg = {};
              try {
                const raw = localStorage.getItem("__e2e_prompt_cfg__");
                if (raw) cfg = JSON.parse(raw);
              } catch {}
              if (cfg.failOpenApp) throw cfg.failOpenApp;
              return null;
            }
            if (cmd === "prompt_update") {
              let cfg = {};
              try {
                const raw = localStorage.getItem("__e2e_prompt_cfg__");
                if (raw) cfg = JSON.parse(raw);
              } catch {}
              if (cfg.failCode) throw cfg.failCode;
              return cfg.version || "9.8.7";
            }
            if (cmd === "force_exit_app") return null;
            if (cmd === "plugin:window|is_maximized") return false;
            if (cmd === "plugin:window|is_fullscreen") return !!window.__MOCK_FULLSCREEN__;
            if (cmd === "plugin:window|set_fullscreen") {
              window.__MOCK_FULLSCREEN__ = !!(args && args.value);
              return null;
            }
            if (cmd === "plugin:window|minimize" || cmd === "plugin:window|toggle_maximize") return null;
            if (cmd === "plugin:window|close") {
              window.dispatchEvent(new CustomEvent("rustpdf:close-requested"));
              return null;
            }

            if (cmd === "plugin:dialog|open") {
              const opts = args.options || args;
              if (opts?.directory) return "C:\\\\Temp\\\\OutDir";
              const exts = opts?.filters?.[0]?.extensions || [];
              if (exts.includes("pfx") || exts.includes("p12")) return "C:\\\\Temp\\\\cert.pfx";
              if (exts.includes("png") && !exts.includes("pdf")) {
                if (opts?.multiple) {
                  return Array.isArray(window.__NEXT_PICK_IMAGES__) ? window.__NEXT_PICK_IMAGES__ : [window.__NEXT_PICK_IMAGES__];
                }
                return "C:\\\\Temp\\\\pic.png";
              }
              if (opts?.multiple) return Array.isArray(window.__NEXT_PICK_PDF__) ? window.__NEXT_PICK_PDF__ : [window.__NEXT_PICK_PDF__];
              return window.__NEXT_PICK_PDF__;
            }
            if (cmd === "plugin:dialog|save") {
              const exts = args?.options?.filters?.[0]?.extensions || args?.filters?.[0]?.extensions || [];
              if (exts.includes("txt")) return "C:\\\\Temp\\\\Exported.txt";
              return "C:\\\\Temp\\\\SavedOutput.pdf";
            }

            if (cmd === "get_startup_files") {
              try {
                const raw = localStorage.getItem("__e2e_startup_files__");
                if (raw) {
                  localStorage.removeItem("__e2e_startup_files__");
                  return JSON.parse(raw);
                }
              } catch {}
              return [];
            }
            if (cmd === "get_detached_startup_doc") return null;
            if (cmd === "detach_tab_to_new_window") return null;
            if (cmd === "probe_tab_drop_target") {
              return window.__MOCK_PEER_TARGET__ || null;
            }
            if (cmd === "clear_tab_drop_preview") return null;
            if (cmd === "transfer_tabs_to_peer_window") {
              if (args.targetPipe || window.__MOCK_PEER_TARGET__) return true;
              return false;
            }
            if (cmd === "take_pending_imported_tabs") return [];
            if (cmd === "list_system_fonts") {
              return [
                { family: "Arial", has_bold: true, has_italic: true },
                { family: "Times New Roman", has_bold: true, has_italic: true }
              ];
            }
            if (cmd === "create_blank_pdf") {
              docCounter += 1;
              const st = createDocState("doc-" + docCounter, "Untitled_" + docCounter + ".pdf", null, docCounter === 1 ? 20 : 2);
              return toDocInfo(st);
            }
            if (cmd === "open_markdown") {
              docCounter += 1;
              const p = String(args.path || "C:\\\\Docs\\\\Notes.md");
              const fileName = p.split(/[\\\\/]/).pop() || "Notes.md";
              return {
                doc_id: "md-" + docCounter,
                file_path: p,
                file_name: fileName,
                content: "# Notes\\n\\nResumed markdown content.",
                dirty: false,
                revision: 1,
                disk_mtime_ms: 1700000000000,
                size_bytes: 34,
              };
            }
            if (cmd === "check_markdown_disk_changed") {
              return { changed: false, disk_mtime_ms: 1700000000000 };
            }
            if (cmd === "close_markdown") return null;
            if (cmd === "open_pdf") {
              let holdPath = null;
              try { holdPath = localStorage.getItem("__e2e_hold_open_path__"); } catch {}
              if (holdPath && String(args.path) === holdPath) {
                try { localStorage.removeItem("__e2e_hold_open_path__"); } catch {}
                await new Promise((resolve) => {
                  window.__E2E_RELEASE_OPEN__ = resolve;
                });
                window.__E2E_RELEASE_OPEN__ = null;
              }
              if (String(args.path).includes("missing-after-update")) {
                throw new Error("File not found");
              }
              if (String(args.path).includes("locked") && args.password !== "secret123") {
                throw new Error("Invalid password (code 4)");
              }
              docCounter += 1;
              const name = String(args.path).split(/[\\\\/]/).pop() || "Opened.pdf";
              const pageCnt = name.includes("big200") ? 200 : 10;
              const st = createDocState("doc-" + docCounter, name, args.path, pageCnt);
              st.is_encrypted = String(args.path).includes("locked");
              return toDocInfo(st);
            }
            if (cmd === "close_doc") {
              docs.delete(args.docId);
              return null;
            }
            if (cmd === "save_doc") {
              const st = docs.get(args.docId);
              if (args.targetPath) {
                st.file_path = args.targetPath;
                st.file_name = String(args.targetPath).split(/[\\\\/]/).pop();
              }
              st.dirty = false;
              return toDocInfo(st);
            }
            if (cmd === "get_bookmarks") {
              return [
                {
                  title: "Chapter 1",
                  page_index: 2,
                  children: [{ title: "Section 1.1", page_index: 7, children: [] }]
                }
              ];
            }
            if (cmd === "search_doc") {
              return [
                { page_index: 3, snippet: "Matched keyword on page 4", rects: [{ x: 0.2, y: 0.3, w: 0.2, h: 0.03 }], from_ocr: false },
                { page_index: 8, snippet: "Second match on page 9", rects: [{ x: 0.3, y: 0.4, w: 0.15, h: 0.03 }], from_ocr: false }
              ];
            }
            if (cmd === "search_smart") {
              const q = String(args.query || "").trim().toLowerCase();
              const ids = Array.isArray(args.docIds) ? args.docIds : [];
              if (q === "thanh taon") {
                return {
                  query: args.query,
                  docs: ids.map(id => ({ doc_id: id, file_name: docs.get(id)?.file_name || id, matches: [], ocr_pages_scanned: 1 })),
                  total_matches: 0,
                  total_ocr_pages: ids.length,
                  suggestions: [
                    { term: "thanh toán", count: 5, similarity: 0.91 },
                    { term: "tạm ứng", count: 2, similarity: 0.72 }
                  ]
                };
              }
              const docResults = ids.map((id, idx) => {
                const st = docs.get(id);
                return {
                  doc_id: id,
                  file_name: st?.file_name || id,
                  matches: [
                    {
                      page_index: idx === 0 ? 3 : 1,
                      snippet: "Matched " + args.query + " in " + (st?.file_name || id),
                      rects: [{ x: 0.2, y: 0.3, w: 0.2, h: 0.03 }],
                      from_ocr: idx === 1
                    },
                    ...(idx === 0 ? [{
                      page_index: 8,
                      snippet: "Second match on page 9",
                      rects: [{ x: 0.3, y: 0.4, w: 0.15, h: 0.03 }],
                      from_ocr: false
                    }] : [])
                  ],
                  ocr_pages_scanned: idx === 1 ? 2 : 0
                };
              });
              const totalMatches = docResults.reduce((a, d) => a + d.matches.length, 0);
              const totalOcr = docResults.reduce((a, d) => a + d.ocr_pages_scanned, 0);
              return {
                query: args.query,
                docs: docResults,
                total_matches: totalMatches,
                total_ocr_pages: totalOcr,
                suggestions: []
              };
            }
            if (cmd === "render_page" || cmd === "render_page_masked" || cmd === "render_page_tile" || cmd === "render_thumbnail") {
              return PNG_1X1.buffer.slice(0);
            }
            if (cmd === "set_window_theme") {
              return null;
            }
            if (cmd === "get_user_preferences") {
              try {
                const raw = localStorage.getItem("__e2e_backend_prefs__");
                return raw ? JSON.parse(raw) : null;
              } catch {
                return null;
              }
            }
            if (cmd === "set_user_preferences") {
              let cur = { theme: "light", lang: "en" };
              try {
                const raw = localStorage.getItem("__e2e_backend_prefs__");
                if (raw) cur = { ...cur, ...JSON.parse(raw) };
              } catch {}
              if (args.theme === "dark" || args.theme === "light") cur.theme = args.theme;
              if (args.lang === "vi" || args.lang === "en") cur.lang = args.lang;
              try {
                localStorage.setItem("__e2e_backend_prefs__", JSON.stringify(cur));
              } catch {}
              return cur;
            }
            if (cmd === "list_page_objects") {
              const st = docs.get(args.docId);
              const list = st?.objectsByPage?.[args.pageIndex] || [];
              return list.map(o => ({
                ...o,
                norm_rect: { ...o.norm_rect },
                shape_text: o.shape_text ? { ...o.shape_text } : null
              }));
            }
            if (cmd === "transform_object") {
              const st = docs.get(args.docId);
              const target = (st.objectsByPage[args.pageIndex] || []).find(o => o.index === args.objIndex);
              if (target) {
                const nw = target.norm_rect.w * (args.scaleX ?? 1);
                const nh = target.norm_rect.h * (args.scaleY ?? 1);
                target.norm_rect = {
                  x: target.norm_rect.x + (args.dxNorm ?? 0) - (nw - target.norm_rect.w) * 0.5,
                  y: target.norm_rect.y + (args.dyNorm ?? 0) - (nh - target.norm_rect.h) * 0.5,
                  w: nw,
                  h: nh
                };
                if (args.rotateDeg) {
                  let r = ((target.rotation_deg || 0) - args.rotateDeg + 180) % 360;
                  if (r < 0) r += 360;
                  target.rotation_deg = r - 180;
                }
              }
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "transform_objects_batch") {
              const st = docs.get(args.docId);
              const list = st.objectsByPage[args.pageIndex] || [];
              const idSet = new Set(args.objIndices || []);
              for (const target of list) {
                if (!idSet.has(target.index)) continue;
                const nw = target.norm_rect.w * (args.scaleX ?? 1);
                const nh = target.norm_rect.h * (args.scaleY ?? 1);
                target.norm_rect = {
                  x: target.norm_rect.x + (args.dxNorm ?? 0) - (nw - target.norm_rect.w) * 0.5,
                  y: target.norm_rect.y + (args.dyNorm ?? 0) - (nh - target.norm_rect.h) * 0.5,
                  w: nw,
                  h: nh
                };
                if (args.rotateDeg) {
                  let r = ((target.rotation_deg || 0) - args.rotateDeg + 180) % 360;
                  if (r < 0) r += 360;
                  target.rotation_deg = r - 180;
                }
              }
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "set_object_style") {
              const st = docs.get(args.docId);
              const target = (st.objectsByPage[args.pageIndex] || []).find(o => o.index === args.objIndex);
              if (target) {
                if (args.fillRgba) target.fill_rgba = [...args.fillRgba];
                if (args.strokeRgba) target.stroke_rgba = [...args.strokeRgba];
                if (args.strokeWidth !== null && args.strokeWidth !== undefined) target.stroke_width = args.strokeWidth;
              }
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "set_object_style_ext") {
              const st = docs.get(args.docId);
              const req = args.req || {};
              const idSet = new Set(req.obj_indices || []);
              for (const target of st.objectsByPage[args.pageIndex] || []) {
                if (!idSet.has(target.index)) continue;
                if (req.fill_rgba) target.fill_rgba = [...req.fill_rgba];
                if (req.stroke_rgba) target.stroke_rgba = [...req.stroke_rgba];
                if (req.stroke_width !== null && req.stroke_width !== undefined) target.stroke_width = req.stroke_width;
                if (req.opacity !== null && req.opacity !== undefined) target.opacity = req.opacity;
                if (req.dash_pattern) target.dash_pattern = [...req.dash_pattern];
                if (req.line_cap !== null && req.line_cap !== undefined) target.line_cap = req.line_cap;
                if (req.line_join !== null && req.line_join !== undefined) target.line_join = req.line_join;
              }
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "set_shape_text") {
              const st = docs.get(args.docId);
              const target = (st.objectsByPage[args.pageIndex] || []).find(o => o.index === args.objIndex);
              if (target) {
                target.shape_text = args.spec?.text?.trim() ? { ...args.spec } : null;
              }
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "replace_text_object") {
              const st = docs.get(args.docId);
              const target = (st.objectsByPage[args.pageIndex] || []).find(o => o.index === args.objIndex);
              if (target) target.text = args.newText;
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "add_text_object") {
              const st = docs.get(args.docId);
              const list = st.objectsByPage[args.pageIndex] || (st.objectsByPage[args.pageIndex] = []);
              const nextIdx = list.reduce((m, o) => Math.max(m, o.index + 1), 0);
              list.push({
                index: nextIdx,
                obj_type: "text",
                norm_rect: { x: args.normX, y: args.normY, w: 0.25, h: 0.04 },
                pdf_bounds: [0, 0, 100, 20],
                fill_rgba: args.fillRgba,
                stroke_rgba: [0, 0, 0, 0],
                stroke_width: 0,
                text: args.text,
                font_name: args.fontFamily,
                font_size: args.fontSize,
                matrix: [1, 0, 0, 1, 0, 0]
              });
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "insert_rect_object" || cmd === "insert_image_object" || cmd === "insert_shape_object") {
              const st = docs.get(args.docId);
              const list = st.objectsByPage[args.pageIndex] || (st.objectsByPage[args.pageIndex] = []);
              const nextIdx = list.reduce((m, o) => Math.max(m, o.index + 1), 0);
              const req = args.req || {};
              list.push({
                index: nextIdx,
                obj_type: cmd === "insert_image_object" ? "image" : "path",
                norm_rect: req.norm_rect || args.normRect,
                pdf_bounds: [0, 0, 100, 100],
                fill_rgba: req.fill_rgba || args.fillRgba || [0, 0, 0, 255],
                stroke_rgba: req.stroke_rgba || args.strokeRgba || [0, 0, 0, 0],
                stroke_width: req.stroke_width ?? args.strokeWidth ?? 0,
                text: null,
                font_name: null,
                font_size: null,
                matrix: [1, 0, 0, 1, 0, 0],
                rotation_deg: 0,
                opacity: 1,
                dash_pattern: req.dash_pattern || [],
                line_cap: req.line_cap || 0,
                line_join: req.line_join || 0
              });
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "replace_image_object") {
              const st = docs.get(args.docId);
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "delete_object") {
              const st = docs.get(args.docId);
              const list = st.objectsByPage[args.pageIndex] || [];
              st.objectsByPage[args.pageIndex] = list.filter(o => o.index !== args.objIndex);
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "delete_objects_batch") {
              const st = docs.get(args.docId);
              const idSet = new Set(args.objIndices || []);
              const list = st.objectsByPage[args.pageIndex] || [];
              st.objectsByPage[args.pageIndex] = list.filter(o => !idSet.has(o.index));
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "reorder_object_z") {
              const st = docs.get(args.docId);
              const list = st.objectsByPage[args.pageIndex] || [];
              const pos = list.findIndex(o => o.index === args.objIndex);
              if (pos >= 0) {
                const [item] = list.splice(pos, 1);
                if (args.toFront) list.push(item);
                else list.unshift(item);
                list.forEach((o, i) => { o.index = i; });
              }
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "reorder_object_z_step") {
              const st = docs.get(args.docId);
              const list = st.objectsByPage[args.pageIndex] || [];
              const pos = list.findIndex(o => o.index === args.objIndex);
              if (pos >= 0 && list.length > 1) {
                const [item] = list.splice(pos, 1);
                if (args.mode === "front") list.push(item);
                else if (args.mode === "back") list.unshift(item);
                else if (args.mode === "forward") list.splice(Math.min(list.length, pos + 1), 0, item);
                else if (args.mode === "backward") list.splice(Math.max(0, pos - 1), 0, item);
                else list.splice(pos, 0, item);
                list.forEach((o, i) => { o.index = i; });
              }
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "align_objects") {
              const st = docs.get(args.docId);
              const list = st.objectsByPage[args.pageIndex] || [];
              const items = list.filter(o => (args.objIndices || []).includes(o.index));
              if (items.length >= 2) {
                const minX = Math.min(...items.map(o => o.norm_rect.x));
                const maxR = Math.max(...items.map(o => o.norm_rect.x + o.norm_rect.w));
                const minY = Math.min(...items.map(o => o.norm_rect.y));
                const maxB = Math.max(...items.map(o => o.norm_rect.y + o.norm_rect.h));
                for (const o of items) {
                  if (args.op === "left") o.norm_rect.x = minX;
                  else if (args.op === "right") o.norm_rect.x = maxR - o.norm_rect.w;
                  else if (args.op === "center_h") o.norm_rect.x = (minX + maxR - o.norm_rect.w) * 0.5;
                  else if (args.op === "top") o.norm_rect.y = minY;
                  else if (args.op === "bottom") o.norm_rect.y = maxB - o.norm_rect.h;
                  else if (args.op === "center_v") o.norm_rect.y = (minY + maxB - o.norm_rect.h) * 0.5;
                }
              }
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "duplicate_objects") {
              const st = docs.get(args.docId);
              const list = st.objectsByPage[args.pageIndex] || (st.objectsByPage[args.pageIndex] = []);
              const newIndices = [];
              let nextIdx = list.reduce((m, o) => Math.max(m, o.index + 1), 0);
              for (const idx of new Set(args.objIndices || [])) {
                const src = list.find(o => o.index === idx);
                if (!src) continue;
                const copy = {
                  ...src,
                  index: nextIdx,
                  norm_rect: {
                    ...src.norm_rect,
                    x: src.norm_rect.x + (args.offsetNormX ?? 0.02),
                    y: src.norm_rect.y + (args.offsetNormY ?? 0.02)
                  },
                  shape_text: src.shape_text ? { ...src.shape_text } : null
                };
                list.push(copy);
                newIndices.push(nextIdx);
                nextIdx += 1;
              }
              mutate(st);
              return [toDocInfo(st), newIndices];
            }
            if (cmd === "ungroup_form_object") {
              const st = docs.get(args.docId);
              const list = st.objectsByPage[args.pageIndex] || [];
              const pos = list.findIndex(o => o.index === args.formObjIndex);
              if (pos >= 0) {
                const base = list[pos];
                const nextIdx = list.reduce((m, o) => Math.max(m, o.index + 1), 0);
                list.splice(pos, 1,
                  { ...base, index: nextIdx, obj_type: "path", norm_rect: { ...base.norm_rect, w: base.norm_rect.w * 0.5 } },
                  { ...base, index: nextIdx + 1, obj_type: "path", norm_rect: { ...base.norm_rect, x: base.norm_rect.x + base.norm_rect.w * 0.5, w: base.norm_rect.w * 0.5 } }
                );
              }
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "undo") {
              const st = docs.get(args.docId);
              if (st.undoCount > 0) {
                st.undoCount -= 1;
                st.redoCount += 1;
                st.revision += 1;
              }
              return toDocInfo(st);
            }
            if (cmd === "redo") {
              const st = docs.get(args.docId);
              if (st.redoCount > 0) {
                st.redoCount -= 1;
                st.undoCount += 1;
                st.revision += 1;
              }
              return toDocInfo(st);
            }
            if (cmd === "rotate_pages") {
              const st = docs.get(args.docId);
              for (const idx of args.pages || []) {
                const p = st.pages[idx];
                if (p) p.rotation = (p.rotation + args.deltaSteps90 + 4) % 4;
              }
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "delete_pages") {
              const st = docs.get(args.docId);
              const uniq = Array.from(new Set(args.pages || [])).sort((a, b) => a - b);
              if (uniq.length === 0) return toDocInfo(st);
              if (uniq.some((p) => p < 0 || p >= st.pages.length)) {
                throw new Error("Page index out of range");
              }
              if (uniq.length >= st.pages.length) {
                throw new Error("Cannot delete all pages");
              }
              const delSet = new Set(uniq);
              st.pages = st.pages
                .filter((_, i) => !delSet.has(i))
                .map((p, i) => ({ ...p, index: i }));
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "insert_blank_page") {
              const st = docs.get(args.docId);
              const at = args.at ?? 0;
              const like = args.like ?? 0;
              if (at < 0 || at > st.pages.length || like < 0 || like >= st.pages.length) {
                throw new Error("Page index out of range");
              }
              const src = st.pages[like];
              const swapped = (src.rotation % 2) !== 0;
              st.pages.splice(at, 0, {
                index: at,
                width_pt: swapped ? src.height_pt : src.width_pt,
                height_pt: swapped ? src.width_pt : src.height_pt,
                rotation: 0
              });
              st.pages = st.pages.map((p, i) => ({ ...p, index: i }));
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "detect_blank_pages") {
              const st = docs.get(args.docId);
              const total = st?.pages?.length || 0;
              if (total > 0) {
                window.__E2E_EMIT__("blank-pages-progress", {
                  done: total,
                  total,
                  page_index: total - 1
                });
              }
              if (window.__E2E_BLANK_PAGES_DELAY__) {
                await new Promise((r) => setTimeout(r, window.__E2E_BLANK_PAGES_DELAY__));
              }
              return (window.__E2E_BLANK_PAGES__ || []).map((x) => ({ ...x }));
            }
            if (cmd === "cancel_detect_blank_pages") {
              return null;
            }
            if (cmd === "smart_auto_rotate") {
              const st = docs.get(args.docId);
              mutate(st);
              return [[[0, 1]], toDocInfo(st)];
            }
            if (cmd === "crop_pages" || cmd === "resize_pages" || cmd === "apply_page_numbers" || cmd === "apply_watermark") {
              const st = docs.get(args.docId);
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "split_page_grid") {
              const st = docs.get(args.docId);
              st.pages.push({ index: st.pages.length, width_pt: 420.94, height_pt: 595.28, rotation: 0 });
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "organize_pages") {
              const st = docs.get(args.docId);
              st.pages = (args.steps || []).map((_, i) => ({ index: i, width_pt: 595.28, height_pt: 841.89, rotation: 0 }));
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "probe_merge_input") {
              const src = args.input.path || "";
              if (src.includes("broken")) throw new Error("Invalid PDF or password required (code 3)");
              const locked = src.includes("locked");
              const opened = !locked || args.input.password === "secret";
              return { page_count: opened ? 3 : 0, is_encrypted: locked, needs_password: !opened };
            }
            if (cmd === "merge_input_thumb") return PNG_1X1.buffer.slice(0);
            if (cmd === "merge_files_to_doc") {
              docCounter += 1;
              const st = createDocState("doc-" + docCounter, args.fileName, null, 3 * args.inputs.length);
              st.dirty = true;
              return toDocInfo(st);
            }
            if (cmd === "combine_pages_to_doc") {
              if (window.__E2E_COMBINE_FAIL__) {
                const err = window.__E2E_COMBINE_FAIL__;
                window.__E2E_COMBINE_FAIL__ = null;
                throw new Error(err);
              }
              const pages = Array.isArray(args.pages) ? args.pages : [];
              docCounter += 1;
              const outName = args.fileName || "Combined.pdf";
              const st = createDocState("doc-" + docCounter, outName, null, Math.max(1, pages.length));
              st.dirty = true;
              st.is_encrypted = pages.some((p) => docs.get(p.doc_id)?.is_encrypted);
              return toDocInfo(st);
            }
            if (cmd === "split_pdf_to_folder") return ["C:\\\\Temp\\\\OutDir\\\\part1.pdf", "C:\\\\Temp\\\\OutDir\\\\part2.pdf"];
            if (cmd === "extract_pages_to_file" || cmd === "build_nup_to_file" || cmd === "build_booklet_to_file") {
              return args.outputPath || "C:\\\\Temp\\\\SavedOutput.pdf";
            }

            // Text selection, print, export, annotation & compression mock commands
            if (cmd === "get_recent_files") {
              return [
                { path: "C:\\\\Temp\\\\Recent_One.pdf", name: "Recent_One.pdf", opened_at_ms: Date.now() - 60000, size_bytes: 245760 }
              ];
            }
            if (cmd === "remove_recent_file") return [];
            if (cmd === "clear_recent_files") return null;
            if (cmd === "get_page_text_map") {
              const imgCfg = window.__E2E_IMAGE_OCR_CFG__;
              if (imgCfg && imgCfg.pages && Object.prototype.hasOwnProperty.call(imgCfg.pages, args.pageIndex)) {
                const entry = imgCfg.pages[args.pageIndex];
                if (entry.nativeText) {
                  const t = entry.nativeText;
                  const rects = Array.from(t).map((_, i) => [0.10 + i * 0.014, 0.10, 0.012, 0.022]);
                  return { text: t, rects, has_unrecognized_images: !!entry.hasImages };
                }
                return { text: "", rects: [], has_unrecognized_images: !!entry.hasImages };
              }
              if (window.__E2E_LETTERHEAD__) {
                // Second line only, first word squeezed into the left tenth: cuts must follow real positions
                const text = "CỤC QUẢN LÝ ĐẤU THẦU";
                const rects = [...text].map((ch, i) => i < 3 ? [0.14 + i * 0.01, 0.181, 0.01, 0.015] : ch === " " ? [0, 0, 0, 0] : [0.18 + (i - 4) * 0.01625, 0.181, 0.015, 0.015]);
                return { text, rects };
              }
              const txt = "Hello RustPDF CAD";
              const rects = Array.from(txt).map((_, i) => [0.14 + i * 0.015, 0.16, 0.013, 0.03]);
              return { text: txt, rects };
            }
            if (cmd === "get_page_image_text_map") {
              const imgCfg = window.__E2E_IMAGE_OCR_CFG__;
              if (imgCfg?.hold) {
                await new Promise((resolve) => {
                  window.__E2E_RELEASE_IMAGE_OCR__ = resolve;
                });
                window.__E2E_RELEASE_IMAGE_OCR__ = null;
              } else if (imgCfg?.delayMs > 0) {
                await new Promise((r) => setTimeout(r, imgCfg.delayMs));
              }
              const entry = imgCfg?.pages?.[args.pageIndex];
              if (entry?.fail) {
                throw new Error("Mock OCR engine error");
              }
              const ocrText = entry?.ocrText ?? "";
              if (!ocrText) {
                return { text: "", rects: [], has_unrecognized_images: false };
              }
              const cps = Array.from(ocrText);
              const rects = cps.map((ch, i) => ch === " " ? [0.12 + i * 0.018, 0.30, 0.016, 0.028] : [0.12 + i * 0.018, 0.30, 0.016, 0.028]);
              const angles = cps.map(() => 0);
              return { text: ocrText, rects, angles, has_unrecognized_images: false };
            }
            if (cmd === "list_printers") {
              return [
                { name: "Microsoft Print to PDF", is_default: true },
                { name: "HP LaserJet Pro", is_default: false }
              ];
            }
            if (cmd === "print_doc") return null;
            if (cmd === "export_pages_to_images") return ["C:\\\\Temp\\\\OutDir\\\\page_1.png"];
            if (cmd === "export_doc_to_text") return args.outputPath || "C:\\\\Temp\\\\Exported.txt";
            if (cmd === "get_doc_metadata") {
              return {
                title: "Sample Title",
                author: "RustPDF Author",
                subject: "CAD Review",
                keywords: "pdf,cad",
                creator: "RustPDF",
                producer: "PDFium",
                pdf_version: "1.7",
                file_size_bytes: 204800,
                page_count: 20,
                is_encrypted: !!window.__E2E_META_ENCRYPTED__
              };
            }
            if (cmd === "set_doc_metadata") {
              const st = docs.get(args.docId);
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "set_doc_password") {
              window.__E2E_META_ENCRYPTED__ = !!args.newPassword;
              const st = docs.get(args.docId);
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "list_page_annotations") {
              const st = docs.get(args.docId);
              return (st?.annotsByPage?.[args.pageIndex] || []).map(a => ({ ...a }));
            }
            if (cmd === "add_page_annotation") {
              const st = docs.get(args.docId);
              if (!st.annotsByPage) st.annotsByPage = {};
              const list = st.annotsByPage[args.pageIndex] || (st.annotsByPage[args.pageIndex] = []);
              const rect = args.req?.rect || { x: 0.2, y: 0.2, w: 0.2, h: 0.05 };
              list.push({
                index: list.length,
                subtype: args.req?.kind === "note" ? "text" : (args.req?.kind || "highlight"),
                norm_rect: { ...rect },
                color_rgba: args.req?.color_rgba || [255, 234, 0, 120],
                contents: args.req?.contents || args.req?.label || null
              });
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "update_page_annotation") {
              const st = docs.get(args.docId);
              const list = st?.annotsByPage?.[args.pageIndex] || [];
              const target = list.find(a => a.index === args.annotIndex);
              if (target) {
                if (args.newRect) target.norm_rect = { ...args.newRect };
                if (args.newColor) target.color_rgba = args.newColor;
                if (args.newContents !== null && args.newContents !== undefined) target.contents = args.newContents;
              }
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "delete_page_annotation") {
              const st = docs.get(args.docId);
              if (st.annotsByPage?.[args.pageIndex]) {
                st.annotsByPage[args.pageIndex] = st.annotsByPage[args.pageIndex]
                  .filter(a => a.index !== args.annotIndex)
                  .map((a, idx) => ({ ...a, index: idx }));
              }
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "flatten_page_annotations") {
              const st = docs.get(args.docId);
              st.annotsByPage = {};
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "audit_pdf_space") {
              return {
                total_bytes: 4194304,
                images_bytes: 3670016,
                fonts_bytes: 262144,
                content_bytes: 131072,
                metadata_junk_bytes: 98304,
                other_bytes: 32768,
                image_count: 5,
                unique_image_count: 3,
                duplicate_image_bytes: 524288,
                has_signatures: false,
                is_encrypted: false,
                estimated_lossless_bytes: 3571712,
                estimated_min_bytes: 786432
              };
            }
            if (cmd === "compress_pdf") {
              const st = docs.get(args.docId);
              mutate(st);
              return {
                doc_info: toDocInfo(st),
                original_bytes: 512000,
                compressed_bytes: 184320
              };
            }
            if (cmd === "compress_pdf_advanced") {
              const st = docs.get(args.docId);
              if (!args.req?.output_path) mutate(st);
              const tgt = args.req?.target_bytes || 1048576;
              return {
                doc_info: toDocInfo(st),
                original_bytes: 4194304,
                compressed_bytes: Math.min(Math.max(1024, Math.floor(tgt * 0.94)), 1980000),
                target_bytes: args.req?.mode === "target_size" ? tgt : null,
                target_met: true,
                effective_dpi: 150,
                effective_quality: 68,
                images_optimized: 3,
                duplicates_removed: 2,
                junk_bytes_removed: 98304,
                iterations: 4,
                strategy_note: "target_met",
                output_path: args.req?.output_path || null
              };
            }
            if (cmd === "cancel_compress_pdf") {
              return null;
            }
            // Save variants, digital signing & redaction mock commands
            if (cmd === "save_doc_variant") {
              const st = docs.get(args.docId);
              if (args.outputPath) {
                st.file_path = args.outputPath;
                st.file_name = String(args.outputPath).split(/[\\\\/]/).pop();
              }
              st.dirty = false;
              return toDocInfo(st);
            }
            if (cmd === "list_signing_certs") {
              return [];
            }
            if (cmd === "sign_pdf") {
              const st = docs.get(args.docId);
              if (!st.signatures) st.signatures = [];
              st.signatures = st.signatures.map((prev, idx) => ({
                ...prev,
                covers_whole_document: false,
                subsequent_changes: "subsequent_signatures",
                status_detail: "valid_subsequent_signatures",
                signed_revision_end: 160487 + idx * 45000
              }));
              st.signatures.push({
                field_name: "Signature" + (st.signatures.length + 1),
                signer_cn: args.req?.signer_label || "RustPDF Signer",
                issuer_cn: "FastCA SHA-256 R1",
                cert_valid_from: "2025-11-24",
                cert_valid_to: "2028-11-24",
                reason: args.req?.reason || "Approved",
                location: args.req?.location || "Vietnam",
                signing_time: "2026-12-10 00:31:01 +07:00",
                byte_range_valid: true,
                crypto_valid: true,
                covers_whole_document: true,
                trust_status: "trusted",
                status_detail: "valid_trusted",
                doc_mdp_permission: 0,
                is_timestamp: false,
                page_index: args.req?.page_index ?? 0,
                norm_rect: args.req?.rect || { x: 0.62, y: 0.84, w: 0.34, h: 0.12 },
                subsequent_changes: "none",
                sub_filter: "adbe.pkcs7.detached"
              });
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "verify_pdf_signatures") {
              const st = docs.get(args.docId);
              return (st?.signatures || []).map(s => ({ ...s }));
            }
            if (cmd === "restore_signed_revision") {
              return null;
            }
            if (cmd === "apply_redactions") {
              if (window.__E2E_REDACT_FAIL_PAGE__ !== undefined && window.__E2E_REDACT_FAIL_PAGE__ === args.pageIndex) {
                const pg = args.pageIndex + 1;
                window.__E2E_REDACT_FAIL_PAGE__ = undefined;
                throw "REDACT_NESTED: page " + pg + " has content inside a grouped object";
              }
              const st = docs.get(args.docId);
              mutate(st);
              return toDocInfo(st);
            }
            // OCR, reflow editing & Explorer preview mock commands
            if (cmd === "extract_pages_to_doc") {
              docCounter += 1;
              const cnt = Array.isArray(args.pages) && args.pages.length > 0 ? args.pages.length : 1;
              const st = createDocState("doc-" + docCounter, "Extracted_" + docCounter + ".pdf", null, cnt);
              st.dirty = true;
              return toDocInfo(st);
            }
            if (cmd === "build_nup_to_doc") {
              docCounter += 1;
              const st = createDocState("doc-" + docCounter, "Nup_" + docCounter + ".pdf", null, 2);
              st.dirty = true;
              return toDocInfo(st);
            }
            if (cmd === "build_booklet_to_doc") {
              docCounter += 1;
              const st = createDocState("doc-" + docCounter, "Booklet_" + docCounter + ".pdf", null, 2);
              st.dirty = true;
              return toDocInfo(st);
            }
            if (cmd === "read_image_thumb_png") {
              return PNG_1X1.buffer.slice(0);
            }
            if (cmd === "list_ocr_languages") {
              return [
                { tag: "vie+eng", display_name: "Vietnamese + English (Built-in)", is_vietnamese: true },
                { tag: "vie", display_name: "Vietnamese (Built-in)", is_vietnamese: true },
                { tag: "eng", display_name: "English (Built-in)", is_vietnamese: false },
                { tag: "en-US", display_name: "English (United States)", is_vietnamese: false }
              ];
            }
            if (cmd === "ocr_pages") {
              const st = docs.get(args.docId);
              mutate(st);
              return {
                doc_info: toDocInfo(st),
                recognized_text: "RUSTPDF OCR RECOGNIZED TEXT",
                pages_processed: (args.req?.pages || [0]).length,
                words_recognized: 4,
                used_lang: args.req?.lang_tag || "vi"
              };
            }
            if (cmd === "list_page_paragraphs") {
              const st = docs.get(args.docId);
              const pageObjs = st?.objectsByPage?.[args.pageIndex] || [];
              if (!pageObjs.some(o => o.obj_type === "text")) return [];
              if (window.__E2E_LETTERHEAD__) {
                const run = (text, bold) => ({ text, font_family: "Times New Roman", font_size: 13, bold, italic: false, fill_rgba: [0, 0, 0, 255] });
                const line = (text, y, x, w, bold) => ({ text, norm_rect: { x, y, w, h: 0.015 }, baseline_norm: [x, y + 0.013], runs: [run(text, bold)], obj_indices: [0] });
                return [{
                  id: 0, obj_indices: [0, 1], norm_rect: { x: 0.14, y: 0.16, w: 0.3, h: 0.036 }, pdf_bounds: [80, 680, 260, 710],
                  column_width_pt: 178, text: "BỘ TÀI CHÍNH CỤC QUẢN LÝ ĐẤU THẦU", font_name: "Times New Roman", font_size: 13, bold: false, italic: false,
                  fill_rgba: [0, 0, 0, 255], line_count: 2, line_spacing_pt: 17, align: "center", first_baseline_norm: [0.22, 0.173], flows: false,
                  lines: [line("BỘ TÀI CHÍNH", 0.16, 0.22, 0.14, false), line("CỤC QUẢN LÝ ĐẤU THẦU", 0.181, 0.14, 0.3, true)]
                }];
              }
              if (window.__E2E_TWO_PARAS__) {
                return [
                  {
                    id: 0,
                    obj_indices: [0],
                    norm_rect: { x: 0.14, y: 0.16, w: 0.35, h: 0.06 },
                    pdf_bounds: [80, 680, 290, 720],
                    column_width_pt: 210,
                    text: "Paragraph one text.",
                    font_name: "Arial",
                    font_size: 12,
                    bold: false,
                    italic: false,
                    fill_rgba: [27, 31, 39, 255],
                    first_baseline_norm: [0.14, 0.175],
                    line_count: 1
                  },
                  {
                    id: 1,
                    obj_indices: [1],
                    norm_rect: { x: 0.14, y: 0.25, w: 0.35, h: 0.06 },
                    pdf_bounds: [80, 600, 290, 640],
                    column_width_pt: 210,
                    text: "Paragraph two text.",
                    font_name: "Arial",
                    font_size: 12,
                    bold: false,
                    italic: false,
                    fill_rgba: [27, 31, 39, 255],
                    first_baseline_norm: [0.14, 0.265],
                    line_count: 1
                  }
                ];
              }
              return [
                {
                  id: 0,
                  obj_indices: [0],
                  norm_rect: { x: 0.14, y: 0.16, w: 0.45, h: 0.08 },
                  pdf_bounds: [80, 660, 350, 720],
                  column_width_pt: 270,
                  text: "Hello RustPDF paragraph line one.",
                  font_name: "Arial",
                  font_size: 12,
                  bold: false,
                  italic: false,
                  fill_rgba: [27, 31, 39, 255],
                  first_baseline_norm: [0.14, 0.175],
                  line_count: 2
                }
              ];
            }
            if (cmd === "detect_scanned_pages") {
              return window.__E2E_SCAN_PAGES__ || [];
            }
            if (cmd === "preview_scan_clean") {
              const reportObj = {
                page_index: args.pageIndex,
                skew_deg: 0,
                warp_px: 0,
                fg_bytes: 1200,
                bg_bytes: 2400,
                color_kept: true,
                straighten_skipped: !!window.__E2E_SCAN_STRAIGHTEN_SKIPPED__
              };
              const jsonBytes = new TextEncoder().encode(JSON.stringify(reportObj));
              const buf = new ArrayBuffer(8 + jsonBytes.length + PNG_1X1.length + PNG_1X1.length);
              const dv = new DataView(buf);
              dv.setUint32(0, jsonBytes.length, true);
              new Uint8Array(buf, 4, jsonBytes.length).set(jsonBytes);
              dv.setUint32(4 + jsonBytes.length, PNG_1X1.length, true);
              new Uint8Array(buf, 8 + jsonBytes.length, PNG_1X1.length).set(PNG_1X1);
              new Uint8Array(buf, 8 + jsonBytes.length + PNG_1X1.length, PNG_1X1.length).set(PNG_1X1);
              return buf;
            }
            if (cmd === "clean_scanned_pages") {
              const st = docs.get(args.docId);
              mutate(st);
              return {
                doc_info: toDocInfo(st),
                pages: [{ page_index: 0, skew_deg: 0, warp_px: 0, fg_bytes: 1200, bg_bytes: 2400, color_kept: true, straighten_skipped: true }],
                skipped_pages: [],
                original_bytes: 400000,
                new_bytes: 120000
              };
            }
            if (cmd === "cancel_clean_scanned_pages") {
              return null;
            }
            if (cmd === "analyze_photo") {
              const cfg = (window.__E2E_PHOTO_ANALYZE__ && window.__E2E_PHOTO_ANALYZE__[args.path]) || {};
              if (cfg.delayMs > 0) await new Promise((r) => __origSetTimeout(r, cfg.delayMs));
              if (cfg.fail) throw new Error((String(args.path).split(/[\\\\/]/).pop() || "photo") + ": corrupt image");
              return {
                width_px: cfg.width_px || 1200,
                height_px: cfg.height_px || 1600,
                quad: cfg.quad || [[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]],
                confident: cfg.confident !== undefined ? !!cfg.confident : true
              };
            }
            if (cmd === "photo_display_jpeg") {
              const maxSide = Number(args.maxSide || 0);
              if (maxSide > 200) {
                if (window.__E2E_HOLD_PHOTO_DISPLAY__) {
                  await new Promise((resolve) => window.__E2E_PHOTO_DISPLAY_WAITERS__.push(resolve));
                }
                return PNG_PHOTO_HIRES.buffer.slice(0);
              }
              return PNG_PHOTO_THUMB.buffer.slice(0);
            }
            if (cmd === "preview_photo_scan") {
              if (window.__E2E_PHOTO_PREVIEW_FAIL__) {
                throw new Error("preview failed");
              }
              return PNG_PHOTO_PREVIEW.buffer.slice(0);
            }
            if (cmd === "photos_to_scan_pdf") {
              const items = Array.isArray(args.items) ? args.items : [];
              if (window.__E2E_PHOTO_CREATE_FAIL__) {
                const err = window.__E2E_PHOTO_CREATE_FAIL__;
                window.__E2E_PHOTO_CREATE_FAIL__ = null;
                throw new Error(err);
              }
              window.__E2E_EMIT__("photo-scan-progress", { done: 0, total: items.length, page_index: 0 });
              if (window.__E2E_PHOTO_CREATE_HOLD__) {
                await new Promise((resolve, reject) => {
                  photoCreateResolve = resolve;
                  photoCreateReject = reject;
                });
                photoCreateResolve = null;
                photoCreateReject = null;
              }
              window.__E2E_EMIT__("photo-scan-progress", { done: items.length, total: items.length, page_index: Math.max(0, items.length - 1) });
              docCounter += 1;
              const st = createDocState("doc-" + docCounter, "Scan 2026-12-25.pdf", null, Math.max(1, items.length));
              st.dirty = true;
              return toDocInfo(st);
            }
            if (cmd === "cancel_photos_to_scan_pdf") {
              if (photoCreateReject) {
                const rej = photoCreateReject;
                photoCreateReject = null;
                photoCreateResolve = null;
                rej(new Error("cancelled"));
              }
              return null;
            }
            if (cmd === "clear_photo_scan_cache") {
              return null;
            }
            if (cmd === "replace_paragraph_text" || cmd === "split_text_block" || cmd === "join_text_blocks") {
              const st = docs.get(args.docId);
              mutate(st);
              return toDocInfo(st);
            }
            if (cmd === "get_shell_preview_status") {
              return {
                registered: shellPreviewRegistered,
                dll_path: "C:\\\\Program Files\\\\RustPDF\\\\bin\\\\rustpdf_shell_preview.dll",
                dll_exists: true
              };
            }
            if (cmd === "set_shell_preview_registered") {
              shellPreviewRegistered = !!args.enable;
              return {
                registered: shellPreviewRegistered,
                dll_path: "C:\\\\Program Files\\\\RustPDF\\\\bin\\\\rustpdf_shell_preview.dll",
                dll_exists: true
              };
            }
            if (cmd === "get_default_pdf_status") {
              return {
                is_default: defaultPdfActive,
                registered: true,
                current_prog_id: defaultPdfActive ? "RustPDF.Document" : "MSEdgePDF",
                opened_system_settings: false
              };
            }
            if (cmd === "set_default_pdf_app") {
              defaultPdfActive = true;
              return {
                is_default: true,
                registered: true,
                current_prog_id: "RustPDF.Document",
                opened_system_settings: false
              };
            }
            return {};
          }
        };
      `,
    });

    const loadApp = async () => {
      await send("Page.navigate", { url: APP_URL });
      for (let i = 0; i < 120; i++) {
        await sleep(150);
        try {
          const ready = await evalJs(`(() => {
            const img = document.querySelector('.welcome-screen img[src="/logo.png"]');
            return !!(img && img.complete && img.naturalWidth > 0);
          })()`);
          if (ready) break;
        } catch {
          // Ignore transient context destruction during Vite dep re-optimization reload
        }
      }
    };
    await loadApp();

    const viRe = "[àáạảãâầấậẩẫăằắặẳẵèéẹẻẽêềếệểễìíịỉĩòóọỏõôồốộổỗơờớợởỡùúụủũưừứựửữỳýỵỷỹđÀÁẠẢÃÂẦẤẬẨẪĂẰẮẶẲẴÈÉẸẺẼÊỀẾỆỂỄÌÍỊỈĨÒÓỌỎÕÔỒỐỘỔỖƠỜỚỢỞỠÙÚỤỦŨƯỪỨỰỬỮỲÝỴỶỸĐ]";
    const waitForCond = async (expr, timeoutMs = 6000, stepMs = 80) => {
      const end = Date.now() + timeoutMs;
      while (Date.now() < end) {
        try {
          if (await evalJs(expr)) return true;
        } catch {
          // Ignore transient execution-context destruction while the page reloads/navigates
        }
        await sleep(stepMs);
      }
      return false;
    };
    const emitUpdate = (info) =>
      evalJs(`window.__E2E_UPDATE__ = { ...window.__E2E_UPDATE__, ...${JSON.stringify(info)} }; window.__E2E_EMIT__("update-info", window.__E2E_UPDATE__)`);
    let navTokenSeq = 1;
    const navigateAndWait = async (url, readyExpr, timeoutMs = 8000) => {
      const tok = ++navTokenSeq;
      await evalJs(`window.__E2E_PRE_RELOAD__ = ${tok}`);
      await send("Page.navigate", { url });
      return waitForCond(`window.__E2E_PRE_RELOAD__ !== ${tok} && (${readyExpr})`, timeoutMs);
    };
    const closeAllTabs39 = async () => {
      while ((await evalJs(`document.querySelectorAll('.doc-tab').length`)) > 0) {
        await evalJs(`document.querySelector('.doc-tab-close')?.click()`);
        await sleep(60);
        if (await evalJs(`!!document.querySelector('[data-tool="confirm-discard"]')`)) {
          await evalJs(`document.querySelector('[data-tool="confirm-discard"]')?.click()`);
          await sleep(60);
        }
      }
    };

    // Every part starts from a freshly loaded app, so parts pass alone, in order, or side by side.
    let partsRun = 0;
    const startPart = async (part) => {
      if (process.env.E2E_PART && process.env.E2E_PART !== part) return false;
      if (partsRun++ > 0) {
        await send("Emulation.setDeviceMetricsOverride", { width: 1360, height: 860, deviceScaleFactor: 1, mobile: false });
        await evalJs(`localStorage.clear()`);
        await loadApp();
      }
      return true;
    };

    if (await startPart("1-22")) {
    // =========================================================================
    // SUITE 1: Welcome Screen, Transparent Logo, Balanced Buttons & Multi-Tab
    // =========================================================================
    const s1 = await evalJs(`(() => {
      const logo = document.querySelector('.welcome-screen img[src="/logo.png"]');
      const desc = document.querySelector('.welcome-screen p')?.textContent || "";
      const btns = Array.from(document.querySelectorAll('.welcome-actions button'));
      const r = btns.map(b => b.getBoundingClientRect());
      return {
        logoLoaded: !!(logo && logo.complete && logo.naturalWidth > 0),
        desc,
        btnCount: btns.length,
        hDiff: r.length >= 2 ? Math.max(...r.map(x => x.height)) - Math.min(...r.map(x => x.height)) : 999,
        wDiff: r.length >= 2 ? Math.max(...r.map(x => x.width)) - Math.min(...r.map(x => x.width)) : 999,
        cyDiff: r.length >= 2 ? Math.max(...r.map(x => x.top + x.height/2)) - Math.min(...r.map(x => x.top + x.height/2)) : 999,
      };
    })()`);
    assert(s1.logoLoaded, "Suite 1: Brand logo not loaded");
    assert(!s1.desc.includes("Unicode") && !s1.desc.includes("PDFium") && s1.desc.length < 80, `Suite 1: dropDesc too technical: ${s1.desc}`);
    assert(s1.btnCount === 3 && s1.hDiff <= 0.5 && s1.wDiff <= 1.0 && s1.cyDiff <= 0.5, `Suite 1: welcome buttons unbalanced: ${JSON.stringify(s1)}`);

    // Create Doc 1 (20 pages) & Doc 2 (2 pages), verify tab switching & closing
    await evalJs(`document.querySelector('.welcome-actions .secondary-btn').click()`);
    await sleep(350);
    await evalJs(`document.querySelector('[data-tool="qat-new"]').click()`); // Tạo mới
    await sleep(300);
    assert((await evalJs(`document.querySelectorAll('.doc-tab').length`)) === 2, "Suite 1: Expected 2 doc tabs");
    await evalJs(`document.querySelectorAll('.doc-tab-close')[1].click()`); // close Doc 2
    await sleep(200);
    assert((await evalJs(`document.querySelectorAll('.doc-tab').length`)) === 1, "Suite 1: Expected 1 doc tab after close");

    // Verify unified frameless titlebar, 3 Win11 caption controls, Ribbon collapse & zero duplicate logos
    const layoutCheck = await evalJs(`(() => {
      const titlebarLogos = document.querySelectorAll('.qat-bar img.titlebar-brand-icon').length;
      const dupLogos = document.querySelectorAll('.ribbon img, .doc-tabs-bar img, .brand-pill').length;
      const winControls = document.querySelectorAll('.win-controls button').length;
      const zoomOutText = (document.querySelector('[data-tool="zoom-out"] span')?.textContent || "").trim();
      const qat = document.querySelector('.qat-bar')?.getBoundingClientRect();
      const rtabs = document.querySelector('.ribbon-tabs')?.getBoundingClientRect();
      const rbar = document.querySelector('.ribbon-bar')?.getBoundingClientRect();
      const dtabs = document.querySelector('.doc-tabs-bar')?.getBoundingClientRect();
      return {
        titlebarLogos,
        dupLogos,
        winControls,
        zoomOutText,
        orderOk: !!(qat && rtabs && rbar && dtabs && qat.top < rtabs.top && rtabs.top < rbar.top && rbar.top < dtabs.top),
      };
    })()`);
    assert(layoutCheck.titlebarLogos === 1, `Suite 1: Expected 1 titlebar brand icon, got ${layoutCheck.titlebarLogos}`);
    assert(layoutCheck.dupLogos === 0, `Suite 1: Expected 0 duplicate logos in lower bars, got ${layoutCheck.dupLogos}`);
    assert(layoutCheck.winControls === 3, `Suite 1: Expected 3 Win11 caption controls, got ${layoutCheck.winControls}`);
    assert(layoutCheck.zoomOutText && !layoutCheck.zoomOutText.includes("%"), `Suite 1: zoom-out button should not show percentage, got "${layoutCheck.zoomOutText}"`);
    assert(layoutCheck.orderOk, "Suite 1: 4-row vertical order (qat -> ribbon-tabs -> ribbon-bar -> doc-tabs-bar) failed");

    // Verify ribbon collapse / expand chevron toggle
    await evalJs(`document.querySelector('[data-tool="toggle-ribbon-collapse"]').click()`);
    await sleep(60);
    assert((await evalJs(`!document.querySelector('.ribbon-bar')`)), "Suite 1: Ribbon did not collapse");
    await evalJs(`document.querySelector('[data-tool="toggle-ribbon-collapse"]').click()`);
    await sleep(60);
    assert((await evalJs(`!!document.querySelector('.ribbon-bar')`)), "Suite 1: Ribbon did not expand back");

    // Verify Start tab switches to welcome-screen without closing open doc tab, then clicking doc-tab returns to workspace
    await evalJs(`document.querySelector('.start-tab-btn').click()`);
    await sleep(120);
    assert(await evalJs(`!!document.querySelector('.welcome-screen') && document.querySelectorAll('.doc-tab').length === 1`), "Suite 1: Start tab did not show welcome screen while preserving doc tab");
    const rfCheck = await evalJs(`(() => {
      const card = document.querySelector('.recent-files-card');
      const rows = Array.from(document.querySelectorAll('.recent-file-row'));
      if (!card || rows.length === 0) return { ok: true, count: 0 };
      const cr = card.getBoundingClientRect();
      const pathCs = getComputedStyle(rows[0].querySelector('.recent-file-path'));
      const btn = rows[0].querySelector('.recent-file-remove');
      const btnCs = btn ? getComputedStyle(btn) : null;
      const noOverflow = rows.every(r => r.getBoundingClientRect().right <= cr.right + 1);
      const rights = rows.map(r => r.querySelector('.recent-file-remove')?.getBoundingClientRect().right || 0);
      const aligned = rights.every(x => Math.abs(x - rights[0]) <= 1);
      return {
        ok: noOverflow && aligned && pathCs.textOverflow === 'ellipsis' && btnCs?.borderTopStyle === 'none' && btnCs?.backgroundColor === 'rgba(0, 0, 0, 0)',
        count: rows.length,
        noOverflow,
        aligned,
        textOverflow: pathCs.textOverflow,
        border: btnCs?.borderTopStyle,
        bg: btnCs?.backgroundColor,
      };
    })()`);
    assert(rfCheck.ok, `Suite 1: Recent files ellipsis / borderless X alignment failed: ${JSON.stringify(rfCheck)}`);
    await evalJs(`document.querySelector('.doc-tab').click()`);
    await sleep(120);
    assert(await evalJs(`!!document.querySelector('.workspace')`), "Suite 1: Clicking doc-tab did not return to workspace");
    console.log("SUITE 1 PASS: Welcome screen, PNG logo, unified Win11 titlebar, Ribbon collapse & multi-tab lifecycle");

    // =========================================================================
    // SUITE 2: Default Light + EN, Full EN <-> VI Bilingual (0 leaks) & Theme
    // =========================================================================
    // Verify fresh startup defaults: Light theme + English language
    assert((await evalJs(`document.documentElement.getAttribute('data-theme')`)) === "light", "Suite 2: Default theme must be light");
    assert((await evalJs(`document.documentElement.lang`)) === "en", "Suite 2: Default language must be en");
    assert((await evalJs(`document.querySelector('.ribbon-tab-btn').textContent`)) === "Home", "Suite 2: Default UI language must be English (Home tab)");

    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-tool="toggle-theme"]').click()`); // Theme -> dark
    await sleep(60);
    assert((await evalJs(`document.documentElement.getAttribute('data-theme')`)) === "dark", "Suite 2: Dark theme failed");
    assert((await evalJs(`document.documentElement.style.colorScheme`)) === "dark", "Suite 2: Dark colorScheme failed");
    await evalJs(`document.querySelector('[data-tool="toggle-theme"]').click()`); // Theme -> light
    await sleep(60);
    assert((await evalJs(`document.documentElement.getAttribute('data-theme')`)) === "light", "Suite 2: Light theme failed");
    assert((await evalJs(`document.documentElement.style.colorScheme`)) === "light", "Suite 2: Light colorScheme failed");
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'set_window_theme' && c.args.theme === 'dark') && window.__E2E_CALLS__.some(c => c.cmd === 'set_window_theme' && c.args.theme === 'light')`), "Suite 2: set_window_theme IPC missing");
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'set_user_preferences' && c.args.theme === 'dark') && window.__E2E_CALLS__.some(c => c.cmd === 'set_user_preferences' && c.args.theme === 'light')`), "Suite 2: set_user_preferences theme IPC missing");

    // Verify 0 Vietnamese leaks across all EN surfaces (already in default EN mode)
    await sleep(100);
    assert((await evalJs(`document.querySelectorAll('.ribbon-tab-btn').length`)) === 6, "Suite 2: Expected 6 ribbon tabs");
    for (let ti = 0; ti < 6; ti++) {
      await evalJs(`document.querySelectorAll('.ribbon-tab-btn')[${ti}].click()`);
      await sleep(80);
      assert(!(await evalJs(`new RegExp("${viRe}").test(document.body.innerText)`)), `Suite 2: VI leak on EN ribbon tab ${ti}`);
    }
    await evalJs(`document.querySelectorAll('.sidebar-tab')[1].click()`);
    await sleep(80);
    assert(!(await evalJs(`new RegExp("${viRe}").test(document.body.innerText)`)), "Suite 2: VI leak on EN Bookmarks");
    await evalJs(`document.querySelectorAll('.sidebar-tab')[0].click()`);
    // Verify File Backstage (Open, Save As, Export, Optimize) in EN has 0 Vietnamese leaks
    await evalJs(`document.querySelector('[data-tool="file-tab"]').click()`);
    await sleep(80);
    assert(!(await evalJs(`new RegExp("${viRe}").test(document.body.innerText)`)), "Suite 2: VI leak in EN File Backstage (Open)");
    for (const bsTool of ["backstage-save-as", "backstage-export", "backstage-optimize", "backstage-explorer"]) {
      await evalJs(`document.querySelector('[data-tool="${bsTool}"]').click()`);
      await sleep(70);
      assert(!(await evalJs(`new RegExp("${viRe}").test(document.body.innerText)`)), `Suite 2: VI leak in EN File Backstage (${bsTool})`);
    }
    await evalJs(`document.querySelector('[data-tool="backstage-back"]').click()`);
    await sleep(60);
    // Verify PrintModal in EN has 0 Vietnamese leaks
    await keyPress("p", "KeyP", 2 /* Ctrl */);
    await sleep(120);
    assert(!(await evalJs(`new RegExp("${viRe}").test(document.body.innerText)`)), "Suite 2: VI leak in EN PrintModal");
    await evalJs(`document.querySelector('.modal-foot .secondary-btn').click()`);
    await sleep(60);
    // Verify SignSecurityModal (Digital Sign & Verify Signatures) in EN has 0 Vietnamese leaks
    await evalJs(`document.querySelector('[data-ribbon-tab="protect"]').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="digital-sign"]').click()`);
    await sleep(100);
    assert(!(await evalJs(`new RegExp("${viRe}").test(document.body.innerText)`)), "Suite 2: VI leak in EN Digital Sign modal");
    await evalJs(`document.querySelector('.modal-foot .secondary-btn').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="verify-sig"]').click()`);
    await sleep(100);
    assert(!(await evalJs(`new RegExp("${viRe}").test(document.body.innerText)`)), "Suite 2: VI leak in EN Verify Signatures modal");
    await evalJs(`document.querySelector('.modal-foot .primary-btn').click()`);
    await sleep(60);
    for (const m of [
      { tab: "page", tool: "split-page" }, { tab: "page", tool: "resize-page" }, { tab: "document", tool: "split-file" }, { tab: "document", tool: "merge" },
      { tab: "document", tool: "nup" }, { tab: "document", tool: "booklet" }, { tab: "page", tool: "page-numbers" }, { tab: "page", tool: "watermark" }
    ]) {
      await evalJs(`document.querySelector('[data-ribbon-tab="${m.tab}"]').click()`);
      await sleep(50);
      await evalJs(`document.querySelector('[data-tool="${m.tool}"]').click()`);
      await sleep(80);
      assert(!(await evalJs(`new RegExp("${viRe}").test(document.body.innerText)`)), `Suite 2: VI leak in modal tab=${m.tab} tool=${m.tool}`);
      await evalJs(`document.querySelector('.modal-foot .secondary-btn').click()`);
      await sleep(50);
    }
    await evalJs(`document.querySelector('[data-tool="toggle-lang"]').click()`); // EN -> VI
    await evalJs(`document.querySelector('[data-ribbon-tab="home"]').click()`);
    await sleep(120);
    assert((await evalJs(`document.querySelector('.ribbon-tab-btn').textContent`)) === "Trang chủ", "Suite 2: Switch EN -> VI failed");
    assert((await evalJs(`document.documentElement.lang`)) === "vi", "Suite 2: html lang did not update to vi");
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'set_user_preferences' && c.args.lang === 'vi')`), "Suite 2: set_user_preferences lang=vi IPC missing");
    await evalJs(`document.querySelector('[data-tool="toggle-lang"]').click()`); // VI -> EN
    await sleep(100);
    assert((await evalJs(`document.querySelector('.ribbon-tab-btn').textContent`)) === "Home", "Suite 2: Switch VI -> EN failed");
    assert((await evalJs(`document.documentElement.lang`)) === "en", "Suite 2: html lang did not update to en");
    console.log("SUITE 2 PASS: Default Light+EN, 100% EN/VI bilingual (0 leaks) & Light/Dark theme");

    // =========================================================================
    // SUITE 3: Continuous Scroll, Sliding Indicator, Thumb Click, Status Nav & Keys
    // =========================================================================
    assert((await evalJs(`document.querySelectorAll('.page-stage').length`)) === 20, "Suite 3: Expected 20 pages");
    const vpCenter = await evalJs(`(() => { const r = document.querySelector('.canvas-viewport').getBoundingClientRect(); return { x: r.left + r.width/2, y: r.top + r.height/2 }; })()`);
    await mouseWheel(vpCenter.x, vpCenter.y, 820);
    await sleep(250);
    const s3 = await evalJs(`(() => {
      const ind = document.querySelector('.thumb-viewport-indicator').getBoundingClientRect();
      const boxes = document.querySelectorAll('.thumb-img-box');
      const t0 = boxes[0].getBoundingClientRect();
      const t1 = boxes[1].getBoundingClientRect();
      return {
        scrollTop: document.querySelector('.canvas-viewport').scrollTop,
        indTop: ind.top, indBottom: ind.bottom,
        t0Top: t0.top, t0Bottom: t0.bottom, t1Top: t1.top, t1Bottom: t1.bottom
      };
    })()`);
    assert(s3.scrollTop > 500 && s3.indTop > s3.t0Top + 20 && s3.indBottom > s3.t1Top + 10 && s3.indBottom < s3.t1Bottom, `Suite 3: Sliding indicator invalid: ${JSON.stringify(s3)}`);

    // Click thumbnail 5 -> page 5
    await evalJs(`document.querySelectorAll('.thumb-card')[4].click()`);
    await sleep(180);
    assert((await evalJs(`document.querySelector('.status-page-input').value`)) === "5", "Suite 3: Thumb click did not jump to page 5");
    // Status bar next/prev + PageDown/PageUp + input jumper
    await evalJs(`document.querySelectorAll('.status-page-nav button')[1].click()`);
    await sleep(120);
    assert((await evalJs(`document.querySelector('.status-page-input').value`)) === "6", "Suite 3: Status next button failed");
    await keyPress("PageDown", "PageDown");
    await sleep(120);
    assert((await evalJs(`document.querySelector('.status-page-input').value`)) === "7", "Suite 3: PageDown failed");
    await keyPress("PageUp", "PageUp");
    await sleep(120);
    assert((await evalJs(`document.querySelector('.status-page-input').value`)) === "6", "Suite 3: PageUp failed");
    await evalJs(`(() => {
      const inp = document.querySelector('.status-page-input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(inp, '1');
      inp.dispatchEvent(new Event('input', { bubbles: true }));
      inp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    })()`);
    await sleep(180);
    assert((await evalJs(`document.querySelector('.status-page-input').value`)) === "1", "Suite 3: Page input jumper failed");

    // Drag viewport indicator frame in Left Sidebar to scrub main canvas + continuous edge auto-scroll
    await evalJs(`document.querySelector('.thumb-list').scrollTop = 0`);
    await sleep(120);
    const indGeom = await evalJs(`(() => {
      const ind = document.querySelector('[data-tool="thumb-viewport-indicator"]').getBoundingClientRect();
      const list = document.querySelector('.thumb-list').getBoundingClientRect();
      return {
        ix: ind.left + ind.width / 2,
        iy: ind.top + ind.height / 2,
        listTop: list.top,
        listBottom: list.bottom
      };
    })()`);
    await mouseMove(indGeom.ix, indGeom.iy, 0);
    await mouseDown(indGeom.ix, indGeom.iy);
    for (let step = 1; step <= 8; step++) {
      await mouseMove(indGeom.ix, indGeom.iy + step * 42, 1);
      await sleep(25);
    }
    let afterDragScrub = null;
    for (let i = 0; i < 15; i++) {
      afterDragScrub = await evalJs(`({
        isDragging: document.querySelector('[data-tool="thumb-viewport-indicator"]').classList.contains('dragging'),
        canvasScroll: document.querySelector('.canvas-viewport').scrollTop,
        pageVal: parseInt(document.querySelector('.status-page-input').value, 10)
      })`);
      if (afterDragScrub.isDragging && afterDragScrub.canvasScroll > 700 && afterDragScrub.pageVal > 1) break;
      await sleep(50);
    }
    assert(
      afterDragScrub.isDragging && afterDragScrub.canvasScroll > 700 && afterDragScrub.pageVal > 1,
      `Suite 3: Thumbnail viewport indicator drag-scrub failed: ${JSON.stringify(afterDragScrub)}`
    );

    // Hold drag at bottom edge of .thumb-list -> continuous downward edge auto-scroll
    await mouseMove(indGeom.ix, indGeom.listBottom - 8, 1);
    let afterBottomEdge = null;
    for (let i = 0; i < 24; i++) {
      afterBottomEdge = await evalJs(`({
        thumbScroll: document.querySelector('.thumb-list').scrollTop,
        canvasScroll: document.querySelector('.canvas-viewport').scrollTop
      })`);
      if (afterBottomEdge.thumbScroll > 80 && afterBottomEdge.canvasScroll > afterDragScrub.canvasScroll + 300) break;
      await sleep(50);
    }
    assert(
      afterBottomEdge.thumbScroll > 80 && afterBottomEdge.canvasScroll > afterDragScrub.canvasScroll + 300,
      `Suite 3: Bottom-edge auto-scroll failed: ${JSON.stringify(afterBottomEdge)} vs ${JSON.stringify(afterDragScrub)}`
    );

    // Hold drag at top edge of .thumb-list -> continuous upward edge auto-scroll
    await mouseMove(indGeom.ix, indGeom.listTop + 8, 1);
    let afterTopEdge = null;
    for (let i = 0; i < 24; i++) {
      afterTopEdge = await evalJs(`({
        thumbScroll: document.querySelector('.thumb-list').scrollTop,
        canvasScroll: document.querySelector('.canvas-viewport').scrollTop
      })`);
      if (afterTopEdge.thumbScroll < afterBottomEdge.thumbScroll - 40 && afterTopEdge.canvasScroll < afterBottomEdge.canvasScroll - 250) break;
      await sleep(50);
    }
    assert(
      afterTopEdge.thumbScroll < afterBottomEdge.thumbScroll - 40 && afterTopEdge.canvasScroll < afterBottomEdge.canvasScroll - 250,
      `Suite 3: Top-edge auto-scroll failed: ${JSON.stringify(afterTopEdge)} vs ${JSON.stringify(afterBottomEdge)}`
    );

    await mouseUp(indGeom.ix, indGeom.listTop + 8);
    await sleep(100);
    assert(
      !(await evalJs(`document.querySelector('[data-tool="thumb-viewport-indicator"]').classList.contains('dragging')`)),
      "Suite 3: Dragging class did not clear after mouseUp"
    );
    // Reset cleanly to Page 1 for Suite 4
    await evalJs(`(() => {
      const inp = document.querySelector('.status-page-input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(inp, '1');
      inp.dispatchEvent(new Event('input', { bubbles: true }));
      inp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    })()`);
    await sleep(180);
    console.log("SUITE 3 PASS: Continuous scroll, sliding indicator drag-scrub & edge auto-scroll, thumb/status/keyboard navigation");

    // =========================================================================
    // SUITE 4: Single-Page Mode + ALL Zoom Controls (Regression Guard!)
    // =========================================================================
    await evalJs(`document.querySelector('.status-bar-group:last-child .status-pill-btn.active').click()`); // -> single
    await sleep(300);
    const singleInit = await evalJs(`(() => {
      const vp = document.querySelector('.canvas-viewport');
      const st = document.querySelectorAll('.page-stage');
      const img = st[0]?.querySelector('img');
      const zoomText = document.querySelector('.status-zoom-pct')?.innerText;
      return { isSingle: vp.classList.contains('single-page'), count: st.length, imgOk: !!(img && img.complete && img.naturalWidth > 0), zoomText, w: st[0]?.getBoundingClientRect().width };
    })()`);
    assert(singleInit.isSingle && singleInit.count === 1 && singleInit.imgOk, `Suite 4: Single init failed: ${JSON.stringify(singleInit)}`);
    const fitPct = parseInt(singleInit.zoomText, 10);

    // Zoom In 3x and verify it STAYS increased after 350ms (does NOT snap back!)
    for (let i = 0; i < 3; i++) {
      await evalJs(`document.querySelector('[data-tool="zoom-in"]').click()`); // ZoomIn
      await sleep(80);
    }
    await sleep(350);
    const afterZoomIn = await evalJs(`({
      pct: parseInt(document.querySelector('.status-zoom-pct').innerText, 10),
      w: document.querySelector('.page-stage').getBoundingClientRect().width
    })`);
    assert(afterZoomIn.pct >= fitPct + 40 && afterZoomIn.w > singleInit.w + 100, `Suite 4: Single-page Zoom In snapped back or failed! fit=${fitPct}% got=${JSON.stringify(afterZoomIn)}`);

    // Zoom Out & verify stays
    await evalJs(`document.querySelector('[data-tool="zoom-out"]').click()`); // ZoomOut
    await sleep(250);
    const afterZoomOutPct = parseInt(await evalJs(`document.querySelector('.status-zoom-pct').innerText`), 10);
    assert(afterZoomOutPct === afterZoomIn.pct - 15, `Suite 4: Zoom Out failed: ${afterZoomIn.pct} -> ${afterZoomOutPct}`);

    // 100% button & verify stays
    await evalJs(`document.querySelector('[data-tool="zoom-100"]').click()`); // 100%
    await sleep(250);
    assert(parseInt(await evalJs(`document.querySelector('.status-zoom-pct').innerText`), 10) === 100, "Suite 4: 100% button failed");

    // Ctrl+Wheel up/down in Single Page mode
    await evalJs(`document.querySelector('.canvas-viewport').dispatchEvent(new WheelEvent('wheel', { deltaY: -120, ctrlKey: true, bubbles: true, cancelable: true }))`);
    await sleep(250);
    assert(parseInt(await evalJs(`document.querySelector('.status-zoom-pct').innerText`), 10) === 115, "Suite 4: Ctrl+Wheel zoom in failed");

    // At 115% (taller than viewport), verify vertical scrolling works inside the page
    const vpScrollBefore = await evalJs(`document.querySelector('.canvas-viewport').scrollTop`);
    await evalJs(`(() => { const vp = document.querySelector('.canvas-viewport'); vp.scrollTop = vp.scrollTop + 200; vp.dispatchEvent(new Event('scroll')); })()`);
    await sleep(150);
    const vpScrollAfter = await evalJs(`document.querySelector('.canvas-viewport').scrollTop`);
    assert(vpScrollAfter > vpScrollBefore, "Suite 4: Single-page zoomed vertical scroll failed");

    // Fit Width & Fit Page
    await evalJs(`document.querySelector('[data-tool="fit-width"]').click()`); // Fit Width
    await sleep(250);
    const fitWidthPct = parseInt(await evalJs(`document.querySelector('.status-zoom-pct').innerText`), 10);
    assert(fitWidthPct > 90, `Suite 4: Fit Width unexpected: ${fitWidthPct}`);
    await evalJs(`document.querySelector('[data-tool="fit-page"]').click()`); // Fit Page
    await sleep(250);
    const fitPagePct2 = parseInt(await evalJs(`document.querySelector('.status-zoom-pct').innerText`), 10);
    assert(fitPagePct2 <= fitPct + 2 && fitPagePct2 >= fitPct - 2, `Suite 4: Fit Page unexpected: ${fitPagePct2} vs ${fitPct}`);

    // Wheel flip Page 1 -> 2 -> 1
    await evalJs(`document.querySelector('.canvas-viewport').dispatchEvent(new WheelEvent('wheel', { deltaY: 120, bubbles: true, cancelable: true }))`);
    await sleep(260);
    assert((await evalJs(`document.querySelector('.status-page-input').value`)) === "2", "Suite 4: Single wheel flip down failed");
    await evalJs(`document.querySelector('.canvas-viewport').dispatchEvent(new WheelEvent('wheel', { deltaY: -120, bubbles: true, cancelable: true }))`);
    await sleep(260);
    assert((await evalJs(`document.querySelector('.status-page-input').value`)) === "1", "Suite 4: Single wheel flip up failed");

    // Back to Continuous mode + test Zoom In + 100%
    await evalJs(`document.querySelector('.status-bar-group:last-child .status-pill-btn.active').click()`);
    await sleep(250);
    assert((await evalJs(`document.querySelectorAll('.page-stage').length`)) === 20, "Suite 4: Return to continuous failed");
    await evalJs(`document.querySelector('[data-tool="zoom-100"]').click()`); // 100%
    await sleep(150);
    assert(parseInt(await evalJs(`document.querySelector('.status-zoom-pct').innerText`), 10) === 100, "Suite 4: Continuous 100% failed");

    // F11 Fullscreen Presentation Mode: keyboard toggle, slide navigation, Esc exit, & Ribbon/HUD round-trip
    await evalJs(`window.__E2E_CALLS__ = []`);
    await keyPress("F11", "F11");
    await sleep(320);
    const fsEnter = await evalJs(`({
      shellFs: document.querySelector('.app-shell').classList.contains('is-fullscreen'),
      mockFs: !!window.__MOCK_FULLSCREEN__,
      hasRibbon: !!document.querySelector('.ribbon'),
      hasStatus: !!document.querySelector('.status-bar'),
      hasHud: !!document.querySelector('[data-tool="present-hud"]'),
      counter: document.querySelector('[data-tool="present-counter"]')?.textContent?.trim(),
      isSingle: document.querySelector('.canvas-viewport')?.classList.contains('single-page')
    })`);
    assert(
      fsEnter.shellFs && fsEnter.mockFs && !fsEnter.hasRibbon && !fsEnter.hasStatus && fsEnter.hasHud && fsEnter.isSingle && fsEnter.counter === "1 / 20",
      `Suite 4: F11 enter fullscreen failed: ${JSON.stringify(fsEnter)}`
    );
    await keyPress("ArrowRight", "ArrowRight");
    await sleep(150);
    assert((await evalJs(`document.querySelector('[data-tool="present-counter"]').textContent.trim()`)) === "2 / 20", "Suite 4: Fullscreen ArrowRight next slide failed");
    await keyPress("ArrowLeft", "ArrowLeft");
    await sleep(150);
    assert((await evalJs(`document.querySelector('[data-tool="present-counter"]').textContent.trim()`)) === "1 / 20", "Suite 4: Fullscreen ArrowLeft prev slide failed");
    await keyPress("Escape", "Escape");
    await sleep(220);
    const fsExit = await evalJs(`({
      shellFs: document.querySelector('.app-shell').classList.contains('is-fullscreen'),
      mockFs: !!window.__MOCK_FULLSCREEN__,
      hasRibbon: !!document.querySelector('.ribbon'),
      hasStatus: !!document.querySelector('.status-bar'),
      pages: document.querySelectorAll('.page-stage').length,
      zoomPct: parseInt(document.querySelector('.status-zoom-pct').innerText, 10)
    })`);
    assert(
      !fsExit.shellFs && !fsExit.mockFs && fsExit.hasRibbon && fsExit.hasStatus && fsExit.pages === 20 && fsExit.zoomPct === 100,
      `Suite 4: Esc exit fullscreen restore failed: ${JSON.stringify(fsExit)}`
    );

    // Ribbon Present button -> HUD Exit button round-trip
    await evalJs(`document.querySelector('[data-tool="fullscreen-present"]').click()`);
    await sleep(250);
    assert(await evalJs(`document.querySelector('.app-shell').classList.contains('is-fullscreen') && !!document.querySelector('[data-tool="present-exit"]')`), "Suite 4: Ribbon Present button failed");
    await evalJs(`document.querySelector('[data-tool="present-exit"]').click()`);
    await sleep(220);
    assert(await evalJs(`!document.querySelector('.app-shell').classList.contains('is-fullscreen') && !!document.querySelector('.ribbon')`), "Suite 4: HUD Exit button failed");
    console.log("SUITE 4 PASS: Single-Page, Continuous Zoom & F11 Fullscreen Presentation Mode");

    // =========================================================================
    // SUITE 5: Window Resize & Sidebar Drag-Resize Smoothness (Regression Guard!)
    // =========================================================================
    for (const [w, h] of [[1200, 780], [1020, 680], [1440, 900], [1360, 860]]) {
      await send("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 1, mobile: false });
      await sleep(50);
    }
    await sleep(150);
    await ensureDrawing();
    // Thumbnails queued by the window resize must finish before counting the ones caused by dragging
    const thumbCount = () => evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'render_thumbnail').length`);
    for (let i = 0, last = -1; i < 20; i++) {
      const now = await thumbCount();
      if (now === last) break;
      last = now;
      await sleep(200);
    }
    assert(parseInt(await evalJs(`document.querySelector('.status-zoom-pct').innerText`), 10) === 100, "Suite 5: Window resize reset zoom unexpectedly");

    await evalJs(`window.__E2E_CALLS__ = []`);
    const resizer = await evalJs(`(() => { const r = document.querySelector('.sidebar-resizer').getBoundingClientRect(); return { x: r.left + r.width/2, y: r.top + r.height/2 }; })()`);
    await mouseMove(resizer.x, resizer.y, 0);
    await ensureDrawing();
    await mouseDown(resizer.x, resizer.y);
    for (let step = 1; step <= 8; step++) {
      await mouseMove(resizer.x + step * 15, resizer.y, 1);
      await sleep(16);
    }
    const midDrag = await evalJs(`({ w: document.querySelector('.sidebar-left').getBoundingClientRect().width, cssVar: document.querySelector('.workspace').style.getPropertyValue('--left-sidebar-w'), isResizing: document.querySelector('.workspace').classList.contains('is-resizing') })`);
    const midDragW = midDrag.w;
    const thumbArgsDuringDrag = await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'render_thumbnail').map(c => [c.args.pageIndex, c.args.maxWidth])`);
    // Widening may reveal a page for the first time (drawn at the old size); redrawing at a new size
    // during the drag is what made it stutter.
    const thumbSizes = new Set(thumbArgsDuringDrag.map(([, w]) => w));
    const thumbCallsDuringDrag = thumbSizes.has(540) || thumbArgsDuringDrag.length > 3 ? thumbArgsDuringDrag.length : 0;
    await mouseUp(resizer.x + 120, resizer.y);
    await sleep(100);
    assert(midDragW >= 320 && thumbCallsDuringDrag === 0, `Suite 5: Smooth left drag failed midDrag=${JSON.stringify(midDrag)} resizer=${JSON.stringify(resizer)} thumbCalls=${JSON.stringify(thumbArgsDuringDrag)}`);

    // Open Right sidebar via header button & drag its resizer
    await evalJs(`document.querySelectorAll('.header-actions button')[1].click()`);
    await sleep(120);
    assert(await evalJs(`!!document.querySelector('.sidebar-right')`), "Suite 5: Right sidebar toggle open failed");
    const rResizer = await evalJs(`(() => { const all = document.querySelectorAll('.sidebar-resizer'); const r = all[1].getBoundingClientRect(); return { x: r.left + r.width/2, y: r.top + r.height/2 }; })()`);
    await mouseMove(rResizer.x, rResizer.y, 0);
    await mouseDown(rResizer.x, rResizer.y);
    await mouseMove(rResizer.x - 60, rResizer.y, 1);
    await mouseUp(rResizer.x - 60, rResizer.y);
    await sleep(100);
    const rightW = await evalJs(`document.querySelector('.sidebar-right').getBoundingClientRect().width`);
    assert(rightW >= 320, `Suite 5: Right sidebar resize failed width=${rightW}`);
    await evalJs(`document.querySelector('.sidebar-right .sidebar-close-btn').click()`);
    await sleep(100);
    assert(!(await evalJs(`!!document.querySelector('.sidebar-right')`)), "Suite 5: Right sidebar close button failed");
    console.log("SUITE 5 PASS: 60fps Window resize & Left/Right sidebar CSS-var drag-resize (0 thumb re-renders)");

    // =========================================================================
    // SUITE 6: Bookmarks & Search
    // =========================================================================
    await evalJs(`window.__NEXT_PICK_PDF__ = "C:\\\\Temp\\\\WithBookmarks.pdf"`);
    await evalJs(`document.querySelector('[data-tool="qat-open"]').click()`); // Mở tệp -> loads get_bookmarks
    await sleep(250);
    await evalJs(`document.querySelectorAll('.sidebar-tab')[1].click()`);
    await sleep(100);
    await evalJs(`(() => { const divs = Array.from(document.querySelectorAll('.sidebar-left .thumb-list div')); const t = divs.filter(d => d.textContent === 'Section 1.1').pop(); t.click(); })()`);
    await sleep(150);
    assert((await evalJs(`document.querySelector('.status-page-input').value`)) === "8", "Suite 6: Bookmark jump failed");
    await evalJs(`document.querySelectorAll('.sidebar-tab')[0].click()`);
    await evalJs(`document.querySelectorAll('.doc-tab-close')[1].click()`); // back to Doc 1
    await sleep(150);
    await keyPress("f", "KeyF", 2);
    assert(await evalJs(`document.activeElement === document.querySelector('.qat-search input')`), "Suite 6: Ctrl+F must go to the search box");
    await evalJs(`document.activeElement.blur()`);

    await evalJs(`(() => {
      const inp = document.querySelector('.qat-search input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(inp, 'keyword');
      inp.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(60);
    await evalJs(`document.querySelector('.qat-search-btn').click()`);
    await sleep(200);
    assert((await evalJs(`document.querySelector('.status-page-input').value`)) === "4", "Suite 6: Search did not jump to first match");
    assert((await evalJs(`document.querySelectorAll('.search-hl').length`)) >= 1, "Suite 6: Search highlight missing");
    assert(await evalJs(`!!document.querySelector('.sidebar-right')`), "Suite 6: Search did not auto-open RightInspector");
    // Clear search
    await evalJs(`(() => {
      const inp = document.querySelector('.qat-search input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(inp, '');
      inp.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await evalJs(`document.querySelector('.qat-search-btn').click()`);
    await sleep(100);
    console.log("SUITE 6 PASS: Nested Bookmarks & Search highlights");

    // =========================================================================
    // SUITE 7: Rotate Left/Right, Auto-Rotate, Undo & Redo
    // =========================================================================
    await evalJs(`(() => {
      const inp = document.querySelector('.status-page-input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(inp, '1');
      inp.dispatchEvent(new Event('input', { bubbles: true }));
      inp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    })()`);
    await sleep(150);
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-ribbon-tab="page"]').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="rotate-left"]').click()`); // Rotate Left
    await evalJs(`document.querySelector('[data-tool="rotate-right"]').click()`); // Rotate Right
    await evalJs(`document.querySelector('[data-ribbon-tab="page"]').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="auto-rotate"]').click()`); // Auto Rotate
    await sleep(150);
    assert((await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'rotate_pages').length`)) === 2, "Suite 7: Rotate calls missing");
    assert((await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'smart_auto_rotate').length`)) === 1, "Suite 7: Auto-rotate call missing");
    await keyPress("z", "KeyZ", 2 /* Ctrl */);
    await sleep(120);
    await keyPress("y", "KeyY", 2 /* Ctrl */);
    await sleep(120);
    assert((await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'undo')`)) && (await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'redo')`)), "Suite 7: Ctrl+Z / Ctrl+Y failed");
    console.log("SUITE 7 PASS: Rotate Left/Right, Auto-Rotate, Undo & Redo");

    // =========================================================================
    // SUITE 8: Strict Text Editing Separation & Add Text
    // =========================================================================
    await evalJs(`document.querySelector('.sidebar-right .sidebar-close-btn')?.click()`); // opened by the search in Suite 6
    await sleep(80);
    await evalJs(`document.querySelector('[data-ribbon-tab="edit"]').click()`); // Edit tab
    await sleep(100);
    await evalJs(`document.querySelector('[data-tool="edit-text"]').click()`); // Edit Text
    await sleep(150);
    // Strict separation: only text objects shown, no non-text objects, no resize handles
    assert((await evalJs(`document.querySelectorAll('.obj-box.type-text').length`)) >= 1 && (await evalJs(`document.querySelectorAll('.obj-box:not(.type-text)').length`)) === 0, "Suite 8: Edit Text must show text objects only");
    await evalJs(`document.querySelector('.obj-box.mode-edit-text').click()`);
    await sleep(120);
    assert((await evalJs(`document.querySelectorAll('.obj-handle').length`)) === 0, "Suite 8: Edit Text must not show object resize handles");
    await evalJs(`document.querySelector('.floating-text-editor').querySelectorAll('button')[0].click()`); // Bold
    await sleep(50);
    await evalJs(`(() => {
      const ta = document.querySelector('.floating-text-editor textarea');
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set;
      setter.call(ta, 'Tiếng Việt Mới');
      ta.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(50);
    await evalJs(`document.querySelector('.floating-text-editor .primary-btn').click()`);
    await sleep(150);
    assert((await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'replace_text_object' && c.args.bold === true && c.args.newText === 'Tiếng Việt Mới')`)), "Suite 8: replace_text_object failed");

    // Add Text mode
    await evalJs(`document.querySelector('[data-tool="add-text"]').click()`); // Add Text
    await sleep(100);
    const stCenter = await evalJs(`(() => { const r = document.querySelector('.page-stage').getBoundingClientRect(); return { x: r.left + r.width*0.5, y: r.top + r.height*0.5 }; })()`);
    await mouseDown(stCenter.x, stCenter.y);
    await mouseUp(stCenter.x, stCenter.y);
    await sleep(100);
    await evalJs(`(() => {
      const ed = document.querySelector('.floating-text-editor');
      const ta = ed.querySelector('textarea');
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set;
      setter.call(ta, 'Added Line');
      ta.dispatchEvent(new Event('input', { bubbles: true }));
      ed.querySelector('.primary-btn').click();
    })()`);
    await sleep(150);
    assert((await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'add_text_object' && c.args.text === 'Added Line')`)), "Suite 8: add_text_object failed");
    console.log("SUITE 8 PASS: Strict Text Editing Separation & Add Text");

    // =========================================================================
    // SUITE 9: Object Editing (All Types Including Text), Crisp 1px Borders, Persistent RightInspector, Resize, Style, Z-Order, Nudge, Insert & Delete
    // =========================================================================
    assert(!(await evalJs(`document.querySelector('[data-tool="edit-all"]')`)), "Suite 9: Edit All button should be removed");
    await evalJs(`document.querySelector('[data-tool="edit-object"]').click()`); // Edit Object
    await sleep(150);
    // Unified Edit Object mode: shows BOTH text & non-text objects
    assert(
      (await evalJs(`document.querySelectorAll('.obj-box.type-text.mode-edit-object').length`)) >= 1 &&
      (await evalJs(`document.querySelectorAll('.obj-box.type-path.mode-edit-object').length`)) >= 1,
      "Suite 9: Edit Object must show both text and non-text objects"
    );

    // Selecting & dragging a text object in Edit Object must move it WITHOUT opening inline text editor
    await evalJs(`window.__E2E_CALLS__ = []`);
    const txtObjPos = await evalJs(`(() => { const r = document.querySelector('.obj-box.type-text.mode-edit-object').getBoundingClientRect(); return { x: r.left + r.width/2, y: r.top + r.height/2 }; })()`);
    await mouseMove(txtObjPos.x, txtObjPos.y, 0);
    await mouseDown(txtObjPos.x, txtObjPos.y);
    await mouseMove(txtObjPos.x + 22, txtObjPos.y + 12, 1);
    await mouseUp(txtObjPos.x + 22, txtObjPos.y + 12);
    await sleep(180);
    assert(
      (await evalJs(`!!document.querySelector('.obj-box.type-text.selected')`)) &&
      !(await evalJs(`document.querySelector('.floating-text-editor, .inline-on-page-editor')`)) &&
      (await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'transform_object')`)),
      "Suite 9: Text object in Edit Object should drag/transform without opening inline text editor"
    );
    const selBorderWidth = await evalJs(`getComputedStyle(document.querySelector('.obj-box.selected')).borderTopWidth`);
    assert(selBorderWidth === "1px", `Suite 9: Expected thin 1px selection border, got ${selBorderWidth}`);

    const o1 = await evalJs(`(() => { const r = document.querySelector('.obj-box.type-path.mode-edit-object').getBoundingClientRect(); return { x: r.left + r.width/2, y: r.top + r.height/2 }; })()`);
    await mouseMove(o1.x, o1.y, 0);
    await mouseDown(o1.x, o1.y);
    await mouseUp(o1.x, o1.y);
    await sleep(120);
    assert(
      (await evalJs(`!!document.querySelector('.obj-box.selected')`)) && !(await evalJs(`!!document.querySelector('.sidebar-right')`)),
      "Suite 9: selecting an object must not open the right panel by itself"
    );
    await openRightPanel();

    // Click empty canvas -> the panel, once opened, stays open and shows .inspector-empty-state
    const emptySpot = await evalJs(`(() => { const r = document.querySelector('.page-stage').getBoundingClientRect(); return { x: r.left + r.width*0.1, y: r.top + Math.min(r.height*0.5, 240) }; })()`);
    await mouseDown(emptySpot.x, emptySpot.y);
    await mouseUp(emptySpot.x, emptySpot.y);
    await sleep(120);
    assert((await evalJs(`!!document.querySelector('.sidebar-right')`)) && (await evalJs(`!!document.querySelector('.inspector-empty-state')`)), "Suite 9: RightInspector auto-closed or missing empty state");

    // Re-select path object
    await mouseDown(o1.x, o1.y);
    await mouseUp(o1.x, o1.y);
    await sleep(100);

    // Drag outside canvas -> exactly 1 transform_object call
    await evalJs(`window.__E2E_CALLS__ = []`);
    const o2 = await evalJs(`(() => { const r = document.querySelector('.obj-box.type-path.mode-edit-object').getBoundingClientRect(); return { x: r.left + r.width/2, y: r.top + r.height/2 }; })()`);
    await mouseDown(o2.x, o2.y);
    await sleep(50);
    await mouseMove(o2.x + 80, o2.y + 30, 1);
    await sleep(50);
    await mouseMove(1350, 850, 1);
    await mouseMove(o2.x + 60, o2.y + 30, 1);
    await mouseUp(o2.x + 60, o2.y + 30);
    await sleep(250);
    assert((await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'transform_object').length`)) === 1, "Suite 9: Expected exactly 1 move transform_object");

    // Move + release delivered before React can render: the drop must use the last pointer position
    await evalJs(`window.__E2E_CALLS__ = []`);
    const quick = await evalJs(`(() => {
      const r = document.querySelector('.obj-box.type-path.mode-edit-object').getBoundingClientRect();
      return { x: r.left + r.width/2, y: r.top + r.height/2, stageW: document.querySelector('.page-stage').getBoundingClientRect().width };
    })()`);
    await mouseMove(quick.x, quick.y, 0);
    await mouseDown(quick.x, quick.y);
    await evalJs(`(() => {
      const fire = (type, dx, buttons) => window.dispatchEvent(new MouseEvent(type, { clientX: ${quick.x} + dx, clientY: ${quick.y}, buttons, altKey: true }));
      fire('mousemove', -10, 1);
      fire('mousemove', -30, 1);
      fire('mousemove', -60, 1);
      fire('mouseup', -60, 0);
    })()`);
    await mouseUp(quick.x, quick.y);
    await sleep(250);
    const quickMoves = await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'transform_object').map(c => c.args)`);
    const quickDx = Number(quickMoves[0]?.dxNorm ?? quickMoves[0]?.dx ?? NaN);
    assert(
      quickMoves.length === 1 && Math.abs(quickDx * quick.stageW + 60) < 2,
      `Suite 9: quick drag-and-drop lost movement: ${JSON.stringify(quickMoves)} (stage ${quick.stageW})`
    );

    // Resize all 4 corners (NW, NE, SW, SE)
    await evalJs(`window.__E2E_CALLS__ = []`);
    for (const [cls, dx, dy] of [["nw", -18, -10], ["ne", 18, -10], ["sw", -18, 10], ["se", 18, 10]]) {
      const h = await evalJs(`(() => { const r = document.querySelector('.obj-handle.${cls}').getBoundingClientRect(); return { x: r.left + r.width/2, y: r.top + r.height/2 }; })()`);
      await mouseMove(h.x, h.y, 0);
      await mouseDown(h.x, h.y);
      await mouseMove(h.x + dx, h.y + dy, 1);
      await mouseUp(h.x + dx, h.y + dy);
      await sleep(250);
    }
    assert((await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'transform_object').length`)) === 4, "Suite 9: Expected 4 corner resize calls");

    // Off-page resize beyond left page boundary + magnetic edge snap
    await evalJs(`window.__E2E_CALLS__ = []`);
    const stageLeftInfo = await evalJs(`(() => {
      const sr = document.querySelector('.page-stage').getBoundingClientRect();
      const wh = document.querySelector('.obj-handle.w').getBoundingClientRect();
      return { stageLeft: sr.left, hx: wh.left + wh.width / 2, hy: wh.top + wh.height / 2 };
    })()`);
    await mouseMove(stageLeftInfo.hx, stageLeftInfo.hy, 0);
    await mouseDown(stageLeftInfo.hx, stageLeftInfo.hy);
    await mouseMove(stageLeftInfo.stageLeft - 28, stageLeftInfo.hy, 1);
    await mouseUp(stageLeftInfo.stageLeft - 28, stageLeftInfo.hy);
    await sleep(250);
    const offPageBox = await evalJs(`(() => {
      const vp = document.querySelector('.canvas-viewport').getBoundingClientRect();
      const sr = document.querySelector('.page-stage').getBoundingClientRect();
      const br = document.querySelector('.obj-box.selected').getBoundingClientRect();
      const wh = document.querySelector('.obj-handle.w').getBoundingClientRect();
      return { vpLeft: vp.left, stageLeft: sr.left, boxLeft: br.left, hx: wh.left + wh.width / 2, hy: wh.top + wh.height / 2 };
    })()`);
    assert(offPageBox.boxLeft < offPageBox.stageLeft - 12 && offPageBox.hx > offPageBox.vpLeft + 4, `Suite 9: Expected off-page object left < stageLeft and handle inside viewport: ${JSON.stringify(offPageBox)}`);

    // Drag back close to page left edge (within 8px snap zone) -> snap guide appears & snaps to edge
    await mouseMove(offPageBox.hx, offPageBox.hy, 0);
    await mouseDown(offPageBox.hx, offPageBox.hy);
    await mouseMove(offPageBox.stageLeft + 3, offPageBox.hy, 1);
    await sleep(60);
    const snapCheck = await evalJs(`(() => ({
      hasGuide: !!document.querySelector('.page-snap-guide.edge-left'),
      brLeft: document.querySelector('.obj-box.selected')?.getBoundingClientRect().left,
      srLeft: document.querySelector('.page-stage')?.getBoundingClientRect().left,
    }))()`);
    assert(snapCheck.hasGuide, `Suite 9: Left edge snap guide did not appear: ${JSON.stringify({ offPageBox, snapCheck })}`);
    await mouseUp(offPageBox.stageLeft + 3, offPageBox.hy);
    await sleep(250);
    const snappedBox = await evalJs(`(() => {
      const sr = document.querySelector('.page-stage').getBoundingClientRect();
      const br = document.querySelector('.obj-box.selected').getBoundingClientRect();
      return { stageLeft: sr.left, boxLeft: br.left };
    })()`);
    assert(Math.abs(snappedBox.boxLeft - snappedBox.stageLeft) <= 3, `Suite 9: Expected snapped box left near stageLeft: ${JSON.stringify(snappedBox)}`);

    // Arrow nudge & Z-order & Style & Insert Rect/Image & Delete
    await evalJs(`window.__E2E_CALLS__ = []`);
    await keyPress("ArrowRight", "ArrowRight");
    await sleep(100);
    await evalJs(`document.querySelector('[data-tool="bring-front"]').click()`); // Bring Front
    await evalJs(`document.querySelector('[data-tool="send-back"]').click()`); // Send Back
    await sleep(250);
    await evalJs(`(() => {
      const col = document.querySelector('.sidebar-right input[type="color"]');
      col.focus();
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(col, '#118844');
      col.dispatchEvent(new Event('input', { bubbles: true }));
      col.dispatchEvent(new Event('change', { bubbles: true }));
      col.blur();
    })()`);
    await sleep(350);
    await evalJs(`document.querySelector('[data-tool="insert-rect"]').click()`); // Insert Rect
    await evalJs(`document.querySelector('[data-tool="insert-image"]').click()`); // Insert Image
    await sleep(150);
    // Verify layer action buttons in RightInspector stay single-line (no wrapping)
    const btnHeights = await evalJs(`Array.from(document.querySelectorAll('.sidebar-right .inspector-action-btn')).map(b => b.getBoundingClientRect().height)`);
    assert(btnHeights.length >= 2 && btnHeights.every(h => h <= 38), `Suite 9: Layer action buttons wrapped: ${JSON.stringify(btnHeights)}`);
    // Verify selecting the inserted image hides Fill/Stroke color pickers
    await evalJs(`document.querySelector('.obj-box.type-image').dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))`);
    await sleep(100);
    assert((await evalJs(`document.querySelectorAll('.sidebar-right input[type="color"]').length`)) === 0, "Suite 9: Image object must not show Fill/Stroke color pickers");
    await evalJs(`document.querySelector('.obj-box.type-path.mode-edit-object').dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))`);
    await sleep(100);
    await keyPress("Delete", "Delete");
    await sleep(150);
    const s9Cmds = await evalJs(`window.__E2E_CALLS__.map(c => c.cmd)`);
    for (const req of ["transform_object", "reorder_object_z", "set_object_style", "insert_rect_object", "insert_image_object", "delete_object"]) {
      assert(s9Cmds.includes(req), `Suite 9: Missing command ${req}`);
    }
    console.log("SUITE 9 PASS: Unified Object Editing (including Text), Thin 1px Borders, Persistent RightInspector, Resize, Style, Z-Order & Delete");
    if (process.env.E2E_STOP_AFTER === "9") return;

    // =========================================================================
    // SUITE 10: Interactive Crop Mode
    // =========================================================================
    await evalJs(`document.querySelector('[data-ribbon-tab="page"]').click()`); // Page tab
    await sleep(80);
    await evalJs(`document.querySelector('.sidebar-right .sidebar-close-btn')?.click()`);
    await sleep(80);
    await evalJs(`document.querySelector('[data-tool="mode-crop"]').click()`); // Crop
    await sleep(150);
    assert((await evalJs(`document.querySelectorAll('.crop-handle').length`)) === 4, "Suite 10: Expected 4 crop handles");
    assert(await evalJs(`!!document.querySelector('.sidebar-right')`), "Suite 10: Crop is applied from the right panel, so it must bring it up");
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('.sidebar-right .primary-btn').click()`); // Apply Crop
    await sleep(150);
    assert((await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'crop_pages')`)), "Suite 10: crop_pages not called");
    assert(
      !(await evalJs(`!!document.querySelector('.crop-handle')`)) && !(await evalJs(`!!document.querySelector('.sidebar-right')`)),
      "Suite 10: leaving Crop must put the panel away again"
    );
    await openRightPanel();
    console.log("SUITE 10 PASS: Interactive Crop mode & Apply");

    // =========================================================================
    // SUITE 11: Organize Studio (including smooth pointer drag-and-drop reorder)
    // =========================================================================
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-tool="organize"]').click()`); // Organize Studio
    await sleep(250);
    assert((await evalJs(`document.querySelectorAll('.org-card').length`)) === 20, "Suite 11: Expected 20 cards");

    // Drag card 0 (Page 1) onto the right half of card 2 (Page 3) -> Page 1 moves to slot #3
    const dragInfo = await evalJs(`(() => {
      const cards = document.querySelectorAll('.org-card');
      const r0 = cards[0].getBoundingClientRect();
      const r2 = cards[2].getBoundingClientRect();
      cards[0].dispatchEvent(new MouseEvent('mousedown', { bubbles: true, cancelable: true, button: 0, clientX: r0.left + r0.width / 2, clientY: r0.top + r0.height / 2 }));
      window.dispatchEvent(new MouseEvent('mousemove', { bubbles: true, cancelable: true, clientX: r0.left + r0.width / 2 + 12, clientY: r0.top + r0.height / 2 }));
      window.dispatchEvent(new MouseEvent('mousemove', { bubbles: true, cancelable: true, clientX: r2.left + r2.width * 0.78, clientY: r2.top + r2.height / 2 }));
      return { ok: true };
    })()`);
    await sleep(60);
    const dragCheck = await evalJs(`(() => {
      const ghost = document.querySelector('[data-tool="org-drag-ghost"]');
      const ghostCard = document.querySelector('.org-drag-ghost-card');
      const gridDragging = !!document.querySelector('.org-grid.is-dragging');
      const dropAfterActive = !!document.querySelector('.org-card.drop-after');
      const line = document.querySelector('.org-drop-line.after');
      const lr = line ? line.getBoundingClientRect() : null;
      const shadow = ghostCard ? getComputedStyle(ghostCard).boxShadow : "none";
      return {
        ghostVisible: !!ghost,
        gridDragging,
        dropAfterActive,
        lineW: lr ? lr.width : 0,
        lineH: lr ? lr.height : 0,
        hasShadow: !!(shadow && shadow !== "none"),
      };
    })()`);
    assert(
      dragCheck.ghostVisible &&
      dragCheck.gridDragging &&
      dragCheck.dropAfterActive &&
      dragCheck.lineW >= 3 &&
      dragCheck.lineH >= 80 &&
      dragCheck.hasShadow,
      `Suite 11: Drag shadow or insertion line check failed: ${JSON.stringify(dragCheck)}`
    );
    await captureShot("e2e-shot-4-org-drag.png");
    await evalJs(`window.dispatchEvent(new MouseEvent('mouseup', { bubbles: true, cancelable: true }))`);
    await sleep(80);
    const labelsAfterDrag = await evalJs(`Array.from(document.querySelectorAll('.org-card')).slice(0, 3).map(el => el.innerText.trim())`);
    assert(
      labelsAfterDrag[0].includes('#1') && labelsAfterDrag[0].includes('2') &&
      labelsAfterDrag[2].includes('#3') && labelsAfterDrag[2].includes('1'),
      `Suite 11: Drag-and-drop reorder failed: ${JSON.stringify(labelsAfterDrag)}`
    );

    await evalJs(`document.querySelectorAll('.org-card')[0].click()`);
    await sleep(60);
    // Verify initial single-selection semantics: plain click selects ONLY 1 card; A4/A3 visible
    assert(
      (await evalJs(`document.querySelectorAll('.org-card.selected').length`)) === 1 &&
      (await evalJs(`!!document.querySelector('[data-tool="org-blank-a4"]')`)) &&
      (await evalJs(`!!document.querySelector('[data-tool="org-blank-a3"]')`)),
      "Suite 11: Expected single selected card with A4/A3 icon buttons visible"
    );

    // Ctrl+Click card #2 -> selects 2 cards AND hides A4/A3 blank-page buttons
    await evalJs(`document.querySelectorAll('.org-card')[1].dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, ctrlKey: true }))`);
    await sleep(60);
    assert(
      (await evalJs(`document.querySelectorAll('.org-card.selected').length`)) === 2 &&
      !(await evalJs(`!!document.querySelector('[data-tool="org-blank-a4"]')`)) &&
      !(await evalJs(`!!document.querySelector('[data-tool="org-blank-a3"]')`)),
      "Suite 11: Multi-select via Ctrl+Click must select 2 cards and hide A4/A3 buttons"
    );

    // Plain click card #1 (index 0) -> single selection restored; Rotate Right + Auto-Rotate
    await evalJs(`document.querySelectorAll('.org-card')[0].click()`);
    await sleep(60);
    assert(
      (await evalJs(`document.querySelectorAll('.org-card.selected').length`)) === 1 &&
      (await evalJs(`!!document.querySelector('[data-tool="org-blank-a4"]')`)),
      "Suite 11: Plain click must restore single selection and A4 button"
    );
    await evalJs(`document.querySelector('[data-tool="org-rotate-right"]').click()`); // Rotate right
    await sleep(60);
    assert(await evalJs(`!!document.querySelector('[data-tool="org-rot-badge"]')`), "Suite 11: Rotation badge missing after Rotate Right");
    await evalJs(`document.querySelector('[data-tool="org-auto-rotate"]').click()`); // Auto-rotate
    await sleep(100);

    // Plain click card #2 (index 1) -> click A4 -> popover opens -> Insert before page #2
    await evalJs(`document.querySelectorAll('.org-card')[1].click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="org-blank-a4"]').click()`);
    await sleep(60);
    assert(
      await evalJs(`!!document.querySelector('[data-tool="org-insert-popover"]')`),
      "Suite 11: Expected Before/After popover on A4 click"
    );
    await evalJs(`document.querySelector('[data-tool="org-insert-before"]').click()`);
    await sleep(60);
    assert(
      (await evalJs(`document.querySelectorAll('.org-card').length`)) === 21,
      "Suite 11: Expected 21 cards after inserting blank A4 before page #2"
    );
    await evalJs(`document.querySelector('.modal-card.wide .primary-btn').click()`); // Apply
    await sleep(200);
    const orgCall = await evalJs(`window.__E2E_CALLS__.find(c => c.cmd === 'organize_pages')`);
    assert(
      (await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'smart_auto_rotate')`)) &&
      orgCall &&
      orgCall.args.steps[0]?.page_index === 1 &&
      orgCall.args.steps[1]?.kind === 'blank_page' &&
      orgCall.args.steps[3]?.page_index === 0,
      `Suite 11: Organize Studio calls or reordered/inserted steps invalid: ${JSON.stringify(orgCall?.args?.steps?.slice(0, 4))}`
    );

    // Re-open Organize Studio & verify Extract Selected opens directly as a NEW unsaved tab (no Save dialog!)
    await evalJs(`window.__E2E_CALLS__ = []`);
    const tabCountBeforeExtract = await evalJs(`document.querySelectorAll('.doc-tab').length`);
    await evalJs(`document.querySelector('[data-tool="organize"]').click()`);
    await sleep(180);
    await evalJs(`document.querySelectorAll('.org-card')[0].click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="org-extract"]').click()`);
    await sleep(200);
    const tabCountAfterExtract = await evalJs(`document.querySelectorAll('.doc-tab').length`);
    assert(
      (await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'extract_pages_to_doc')`)) &&
      !(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'plugin:dialog|save')`)) &&
      tabCountAfterExtract === tabCountBeforeExtract + 1,
      `Suite 11: Extract should open a new unsaved tab directly (${tabCountBeforeExtract} -> ${tabCountAfterExtract})`
    );
    // Close the extracted unsaved tab (discard) so Suite 12 runs on Doc 1 cleanly
    await evalJs(`document.querySelectorAll('.doc-tab-close')[document.querySelectorAll('.doc-tab-close').length - 1].click()`);
    await sleep(100);
    await evalJs(`document.querySelector('[data-tool="confirm-discard"]')?.click()`);
    await sleep(120);
    console.log("SUITE 11 PASS: Organize Studio (drag-drop reorder, rotate, auto-rotate, blank A4, extract-to-tab, apply)");

    // =========================================================================
    // SUITE 12: ALL 7 Page & Layout ToolModals Execution (incl. N-Up & Booklet Live Preview -> New Tab)
    // =========================================================================
    await evalJs(`window.__E2E_CALLS__ = []`);
    for (const [tabId, toolName] of [
      ["page", "split-page"],
      ["page", "resize-page"],
      ["document", "split-file"],
      ["document", "nup"],
      ["document", "booklet"],
      ["page", "page-numbers"],
      ["page", "watermark"],
    ]) {
      await evalJs(`document.querySelector('[data-ribbon-tab="${tabId}"]').click()`);
      await sleep(50);
      await evalJs(`document.querySelector('[data-tool="${toolName}"]').click()`);
      await sleep(100);
      if (toolName === "nup" || toolName === "booklet") {
        const previewCheck = await evalJs(`(() => {
          const sheets = document.querySelectorAll('[data-tool="impose-preview-sheet"]').length;
          const body = document.querySelector('.modal-body.impose-body')?.getBoundingClientRect();
          const grid = document.querySelector('[data-tool="impose-preview-grid"]')?.getBoundingClientRect();
          return { sheets, bodyH: body?.height || 0, gridH: grid?.height || 0 };
        })()`);
        assert(
          previewCheck.sheets >= 1 && previewCheck.gridH >= previewCheck.bodyH * 0.65,
          `Suite 12: Imposition preview layout failed for ${toolName}: ${JSON.stringify(previewCheck)}`
        );
        if (toolName === "nup") {
          await evalJs(`document.querySelector('[data-tool="nup-preset-4"]').click()`);
          await sleep(60);
        }
        if (toolName === "booklet") {
          await sleep(160);
          const requestedLastPage = await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'render_thumbnail' && c.args.pageIndex === 19)`);
          assert(requestedLastPage, "Suite 12: Booklet preview must fetch back-page thumbnail (pageIndex 19)");
          await evalJs(`document.querySelector('[data-tool="booklet-rtl"]').click()`);
          await sleep(60);
        }
      }
      if (toolName === "page-numbers") {
        const pnCheck = await evalJs(`(() => {
          const presets = document.querySelectorAll('[data-tool="pn-preset-btn"]').length;
          const posOpts = Array.from(document.querySelectorAll('[data-tool="pn-position-select"] option')).map(o => o.value);
          const anchors = document.querySelectorAll('[data-tool^="pn-pos-"]').length;
          return { presets, posOpts, anchors };
        })()`);
        assert(
          pnCheck.presets >= 14 &&
          pnCheck.posOpts.length === 6 &&
          pnCheck.posOpts.includes("top-left") &&
          pnCheck.anchors === 6,
          `Suite 12: Page Numbers presets or 6-position controls invalid: ${JSON.stringify(pnCheck)}`
        );
        await evalJs(`document.querySelector('[data-tool="pn-pos-top-left"]').click()`);
        await evalJs(`document.querySelector('[data-tool="pn-preset-btn"][data-format="{ROMAN}"]').click()`);
        await sleep(60);
        const liveTxt = await evalJs(`document.querySelector('[data-tool="pn-live-badge"]')?.textContent?.trim()`);
        assert(liveTxt === "I", `Suite 12: Expected live preview 'I' for {ROMAN}, got '${liveTxt}'`);
      }
      await evalJs(`document.querySelector('.modal-foot .primary-btn').click()`);
      await sleep(140);
      if (toolName === "nup" || toolName === "booklet") {
        // Close newly generated unsaved tab so subsequent modals run on original doc
        await evalJs(`document.querySelectorAll('.doc-tab-close')[document.querySelectorAll('.doc-tab-close').length - 1].click()`);
        await sleep(80);
        await evalJs(`document.querySelector('[data-tool="confirm-discard"]')?.click()`);
        await sleep(100);
      }
    }
    const s12Cmds = await evalJs(`window.__E2E_CALLS__.map(c => c.cmd)`);
    for (const cmd of [
      "split_page_grid", "resize_pages", "split_pdf_to_folder",
      "build_nup_to_doc", "build_booklet_to_doc", "apply_page_numbers", "apply_watermark"
    ]) {
      assert(s12Cmds.includes(cmd), `Suite 12: Missing modal command ${cmd}`);
    }
    console.log("SUITE 12 PASS: All 7 Page & Layout ToolModals (incl. N-Up & Booklet preview -> new tab)");

    // =========================================================================
    // SUITE 13: Save / Save As (Ctrl+S), Password-Protected PDF & 0 Exceptions
    // =========================================================================
    await evalJs(`window.__E2E_CALLS__ = []`);
    await keyPress("s", "KeyS", 2 /* Ctrl */);
    await sleep(120);
    await evalJs(`document.querySelector('[data-ribbon-tab="home"]').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="qat-save-as"]').click()`); // Save As
    await sleep(120);
    assert((await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'save_doc').length`)) === 2, "Suite 13: Save / Save As failed");

    // Password-protected PDF flow (wrong password -> error, then correct password -> unlock)
    await evalJs(`window.__NEXT_PICK_PDF__ = "C:\\\\Temp\\\\locked.pdf"`);
    await evalJs(`document.querySelector('[data-tool="open-file"]').click()`); // Open
    await sleep(150);
    assert(await evalJs(`!!document.querySelector('.modal-card input[type="password"]')`), "Suite 13: Password prompt did not appear");
    await evalJs(`(() => {
      const pw = document.querySelector('.modal-card input[type="password"]');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(pw, 'wrongpass');
      pw.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(60);
    await evalJs(`document.querySelector('.modal-card .primary-btn').click()`);
    await sleep(150);
    assert((await evalJs(`document.querySelector('.modal-card').innerText`)).length > 0, "Suite 13: Password modal disappeared on wrong password");
    await evalJs(`(() => {
      const pw = document.querySelector('.modal-card input[type="password"]');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(pw, 'secret123');
      pw.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(60);
    await evalJs(`document.querySelector('.modal-card .primary-btn').click()`);
    await sleep(250);
    assert((await evalJs(`document.querySelectorAll('.doc-tab').length`)) === 2, "Suite 13: Unlocked PDF did not open tab");
    console.log("SUITE 13 PASS: Save/Save As & Password PDF unlock");

    // =========================================================================
    // SUITE 14: Mouse Text Selection & Ctrl+C Clipboard Copy
    // =========================================================================
    await evalJs(`document.querySelector('[data-ribbon-tab="home"]').click()`); // Home tab
    await sleep(80);
    await evalJs(`document.querySelector('[data-tool="mode-view"]').click()`); // View mode
    await sleep(120);
    const stageRect = await evalJs(`(() => { const r = document.querySelector('.page-stage').getBoundingClientRect(); return { left: r.left, top: r.top, w: r.width, h: r.height }; })()`);
    await mouseMove(stageRect.left + stageRect.w * 0.14, stageRect.top + stageRect.h * 0.17, 0);
    await mouseDown(stageRect.left + stageRect.w * 0.14, stageRect.top + stageRect.h * 0.17);
    await mouseMove(stageRect.left + stageRect.w * 0.35, stageRect.top + stageRect.h * 0.18, 1);
    await mouseUp(stageRect.left + stageRect.w * 0.35, stageRect.top + stageRect.h * 0.18);
    await sleep(150);
    assert((await evalJs(`document.querySelectorAll('.text-sel-rect').length`)) >= 1 && (await evalJs(`!!document.querySelector('.text-sel-toolbar')`)), "Suite 14: Text selection overlay or toolbar missing");
    const selBarRect = await evalJs(`(() => { const r = document.querySelector('.text-sel-toolbar').getBoundingClientRect(); return { width: r.width, height: r.height }; })()`);
    assert(selBarRect.height <= 44 && selBarRect.width <= 360, `Suite 14: .text-sel-toolbar bloated (regression!): ${JSON.stringify(selBarRect)}`);
    await keyPress("c", "KeyC", 2 /* Ctrl */);
    await sleep(120);
    assert(await evalJs(`!!document.querySelector('.toast')`), "Suite 14: Copy toast did not appear on Ctrl+C");
    console.log("SUITE 14 PASS: Mouse Text Selection, Compact Toolbar & Ctrl+C");

    // =========================================================================
    // SUITE 15: Print (Ctrl+P), Export (PNG/TXT) & Doc Info / Password
    // =========================================================================
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-tool="export"]')?.focus()`);
    await sleep(40);
    await keyPress("p", "KeyP", 2 /* Ctrl */);
    await sleep(180);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'list_printers')`), "Suite 15: list_printers not called");
    assert(await evalJs(`!!document.querySelector('.print-modal-card')?.contains(document.activeElement)`), "Suite 15: Print modal must move focus out of background controls");
    await keyPress("Enter", "Enter");
    await sleep(180);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'print_doc')`), "Suite 15: Pressing Enter in Print modal must invoke print_doc");
    assert(await evalJs(`!document.querySelector('.print-modal-card') && !window.__E2E_CALLS__.some(c => c.cmd === 'export_pages_to_images')`), "Suite 15: Enter must submit print and not trigger background button");

    // Export modal -> PNG
    await evalJs(`document.querySelector('[data-tool="export"]').click()`); // Export
    await sleep(100);
    await evalJs(`document.querySelector('.modal-foot .primary-btn').click()`);
    await sleep(150);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'export_pages_to_images')`), "Suite 15: export_pages_to_images not called");

    // Export modal -> TXT
    await evalJs(`document.querySelector('[data-tool="export"]').click()`); // Export
    await sleep(100);
    await evalJs(`(() => {
      const sel = document.querySelector('.modal-body select');
      const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set;
      setter.call(sel, 'txt');
      sel.dispatchEvent(new Event('change', { bubbles: true }));
    })()`);
    await sleep(60);
    await evalJs(`document.querySelector('.modal-foot .primary-btn').click()`);
    await sleep(150);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'export_doc_to_text')`), "Suite 15: export_doc_to_text not called");

    // Doc Info & Security modal
    await evalJs(`document.querySelector('[data-ribbon-tab="protect"]').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="protect-password"]').click()`); // Doc Info
    await sleep(150);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'get_doc_metadata')`), "Suite 15: get_doc_metadata not called");
    await evalJs(`document.querySelector('.modal-foot .primary-btn').click()`); // Save metadata
    await sleep(120);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'set_doc_metadata')`), "Suite 15: set_doc_metadata not called");
    await evalJs(`document.querySelector('.modal-foot .secondary-btn')?.click()`);
    await sleep(80);
    console.log("SUITE 15 PASS: Print (Ctrl+P), Export PNG/TXT & Metadata");

    // =========================================================================
    // SUITE 16: Streamlined Comment Tab, Interactive Annot Select/Move/Delete, Signature Pad & Flatten
    // =========================================================================
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-ribbon-tab="review"]').click()`); // Comment tab
    await sleep(100);
    // Verify streamlined Comment tab tools
    for (const expectedTool of ["annot-stamp", "measure-distance", "measure-area", "measure-calibrate"]) {
      assert(await evalJs(`!!document.querySelector('[data-tool="${expectedTool}"]')`), `Suite 16: Missing streamlined Comment tool ${expectedTool}`);
    }
    assert(!(await evalJs(`!!document.querySelector('[data-tool="annot-ink"]')`)), "Suite 16: annot-ink should be removed from streamlined Comment tab");

    // Highlight drag
    await evalJs(`document.querySelector('[data-tool="annot-highlight"]').click()`); // Highlight
    await sleep(100);
    const revRect = await evalJs(`(() => { const r = document.querySelector('.page-stage').getBoundingClientRect(); return { left: r.left, top: r.top, w: r.width, h: r.height }; })()`);
    await mouseDown(revRect.left + revRect.w * 0.15, revRect.top + 200);
    await mouseMove(revRect.left + revRect.w * 0.4, revRect.top + 225, 1);
    await mouseUp(revRect.left + revRect.w * 0.4, revRect.top + 225);
    await sleep(140);

    // Sticky Note click + popover
    await evalJs(`document.querySelector('[data-tool="annot-note"]').click()`); // Note
    await sleep(80);
    await mouseDown(revRect.left + revRect.w * 0.5, revRect.top + 260);
    await mouseUp(revRect.left + revRect.w * 0.5, revRect.top + 260);
    await sleep(100);
    await evalJs(`(() => {
      const ta = document.querySelector('.floating-text-editor textarea');
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set;
      setter.call(ta, 'Check beam');
      ta.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(80);
    await evalJs(`document.querySelector('.floating-text-editor .primary-btn').click()`);
    await sleep(120);

    // Arrow drag
    await evalJs(`document.querySelector('[data-tool="annot-arrow"]').click()`); // Arrow
    await sleep(80);
    await mouseDown(revRect.left + revRect.w * 0.2, revRect.top + 320);
    await mouseMove(revRect.left + revRect.w * 0.45, revRect.top + 400, 1);
    await mouseUp(revRect.left + revRect.w * 0.45, revRect.top + 400);
    await sleep(120);

    // Stamp tool + Signature Pad modal (opened from RightInspector when Stamp tool is active)
    await evalJs(`document.querySelector('[data-tool="annot-stamp"]').click()`); // Stamp
    await sleep(100);
    await evalJs(`Array.from(document.querySelectorAll('.sidebar-right button')).find(b => b.textContent.includes('ký tay') || b.textContent.includes('Signature')).click()`);
    await sleep(100);
    const sigBox = await evalJs(`(() => { const r = document.querySelector('.signature-pad-canvas').getBoundingClientRect(); return { x: r.left + 30, y: r.top + 30 }; })()`);
    await mouseDown(sigBox.x, sigBox.y);
    await mouseMove(sigBox.x + 80, sigBox.y + 30, 1);
    await mouseUp(sigBox.x + 80, sigBox.y + 30);
    await sleep(80);
    await evalJs(`document.querySelector('.modal-foot .primary-btn').click()`); // Place signature
    await sleep(450);

    // Interactive drawn annotation: select .annot-box, drag to move (update_page_annotation), press Delete (delete_page_annotation)
    assert((await evalJs(`document.querySelectorAll('.annot-box').length`)) >= 1, "Suite 16: Expected interactive .annot-box overlays");
    const annotCenter = await evalJs(`(() => { const r = document.querySelector('.annot-box').getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
    await mouseMove(annotCenter.x, annotCenter.y, 0);
    await mouseDown(annotCenter.x, annotCenter.y);
    await sleep(50);
    await mouseMove(annotCenter.x + 40, annotCenter.y + 20, 1);
    await sleep(50);
    await mouseUp(annotCenter.x + 40, annotCenter.y + 20);
    await sleep(250);
    assert(await evalJs(`!!document.querySelector('.annot-box.selected')`), "Suite 16: Clicking .annot-box did not select it");
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'update_page_annotation')`), "Suite 16: Dragging .annot-box did not call update_page_annotation");
    await keyPress("Delete", "Delete");
    await sleep(160);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'delete_page_annotation')`), "Suite 16: Pressing Delete on selected .annot-box did not call delete_page_annotation");

    // Flatten current page
    await evalJs(`document.querySelector('[data-tool="annot-flatten"]').click()`); // Flatten
    await sleep(150);
    const s16Kinds = await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'add_page_annotation').map(c => c.args.req?.kind)`);
    assert(s16Kinds.length >= 4 && s16Kinds.includes("stamp"), `Suite 16: Expected >= 4 add_page_annotation calls including stamp, got ${JSON.stringify(s16Kinds)}`);
    assert(!(await evalJs(`!!document.querySelector('.modal-backdrop')`)), "Suite 16: Signature pad modal did not close");
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'flatten_page_annotations')`), "Suite 16: flatten_page_annotations not called");
    console.log("SUITE 16 PASS: Streamlined Comment tab, Interactive Annot Select/Move/Delete, Signature Pad & Flatten");

    // =========================================================================
    // SUITE 17: CAD Measurement (Calibrate, Distance, Readable Badge, Burn to PDF) + Screenshot #1
    // =========================================================================
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-tool="measure-calibrate"]').click()`); // Calibrate Scale
    await sleep(120);
    const measRect = await evalJs(`(() => {
      const vp = document.querySelector('.canvas-viewport').getBoundingClientRect();
      const r = document.querySelector('.page-stage').getBoundingClientRect();
      const visTop = Math.max(vp.top + 30, r.top + 30);
      const visBot = Math.min(vp.bottom - 30, r.bottom - 30);
      return { left: r.left, w: r.width, y1: visTop + (visBot - visTop) * 0.35, y2: visTop + (visBot - visTop) * 0.55 };
    })()`);
    await mouseDown(measRect.left + measRect.w * 0.2, measRect.y1);
    await mouseUp(measRect.left + measRect.w * 0.2, measRect.y1);
    await sleep(80);
    await mouseDown(measRect.left + measRect.w * 0.5, measRect.y1);
    await mouseUp(measRect.left + measRect.w * 0.5, measRect.y1);
    await sleep(120);
    assert(await evalJs(`!!document.querySelector('.floating-text-editor .primary-btn')`), "Suite 17: calibEditor did not open");
    await evalJs(`document.querySelector('.floating-text-editor .primary-btn').click()`); // Apply 1000mm
    await sleep(100);

    // Distance 2-click
    await evalJs(`document.querySelector('[data-tool="measure-distance"]').click()`); // Distance
    await sleep(100);
    await mouseDown(measRect.left + measRect.w * 0.2, measRect.y2);
    await mouseUp(measRect.left + measRect.w * 0.2, measRect.y2);
    await sleep(80);
    await mouseDown(measRect.left + measRect.w * 0.45, measRect.y2);
    await mouseUp(measRect.left + measRect.w * 0.45, measRect.y2);
    await sleep(120);
    const badgeInfo = await evalJs(`(() => {
      const b = document.querySelector('.measure-badge');
      const txt = b?.querySelector('.measure-label-text')?.textContent || "";
      const bg = b ? getComputedStyle(b).backgroundColor : "";
      const r = b ? b.getBoundingClientRect() : null;
      return { exists: !!b, txt, bg, w: r?.width || 0, h: r?.height || 0 };
    })()`);
    assert(badgeInfo.exists && badgeInfo.txt.length > 0 && badgeInfo.bg !== "rgb(0, 0, 0)" && badgeInfo.bg !== "rgba(0, 0, 0, 0)", `Suite 17: Crisp readable .measure-badge failed: ${JSON.stringify(badgeInfo)}`);
    // Burn measurement to PDF
    await evalJs(`Array.from(document.querySelectorAll('.sidebar-right .icon-btn')).find(b => b.textContent.includes('PDF'))?.click()`);
    await sleep(120);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'add_page_annotation' && c.args.req?.kind === 'arrow')`), "Suite 17: Burn measurement arrow not called");

    // Area polygon measurement: click 3 vertices inside visible stage intersection, verify inline Finish button appears, press Enter to commit cleanly
    const badgesBeforeArea = await evalJs(`document.querySelectorAll('.measure-badge').length`);
    await evalJs(`document.querySelector('[data-tool="measure-area"]').click()`);
    await sleep(80);
    const areaBox = await evalJs(`(() => {
      const vp = document.querySelector('.canvas-viewport').getBoundingClientRect();
      const r = document.querySelector('.page-stage').getBoundingClientRect();
      const visLeft = Math.max(vp.left + 30, r.left + 30);
      const visRight = Math.min(vp.right - 30, r.right - 30);
      const visTop = Math.max(vp.top + 30, r.top + 30);
      const visBot = Math.min(vp.bottom - 30, r.bottom - 30);
      return { x: visLeft, w: Math.max(80, visRight - visLeft), y: visTop, h: Math.max(80, visBot - visTop) };
    })()`);
    await mouseDown(areaBox.x + areaBox.w * 0.25, areaBox.y + areaBox.h * 0.25);
    await mouseUp(areaBox.x + areaBox.w * 0.25, areaBox.y + areaBox.h * 0.25);
    await sleep(60);
    await mouseDown(areaBox.x + areaBox.w * 0.70, areaBox.y + areaBox.h * 0.25);
    await mouseUp(areaBox.x + areaBox.w * 0.70, areaBox.y + areaBox.h * 0.25);
    await sleep(60);
    await mouseDown(areaBox.x + areaBox.w * 0.48, areaBox.y + areaBox.h * 0.78);
    await mouseUp(areaBox.x + areaBox.w * 0.48, areaBox.y + areaBox.h * 0.78);
    await sleep(80);
    const areaDiag = await evalJs(`({
      hasFinish: !!document.querySelector('[data-tool="measure-finish-btn"]'),
      areaActive: document.querySelector('[data-tool="measure-area"]')?.classList.contains('active'),
      circles: document.querySelectorAll('.annot-svg-layer circle').length,
      badges: document.querySelectorAll('.measure-badge').length,
    })`);
    assert(
      areaDiag.hasFinish,
      `Suite 17: Expected inline Finish (Enter) button during Area polygon draft: ${JSON.stringify(areaDiag)}`
    );
    await keyPress("Enter", "Enter");
    await sleep(100);
    const badgesAfterArea = await evalJs(`document.querySelectorAll('.measure-badge').length`);
    const finishBtnGone = await evalJs(`!document.querySelector('[data-tool="measure-finish-btn"]')`);
    assert(
      finishBtnGone && badgesAfterArea === badgesBeforeArea + 1,
      `Suite 17: Pressing Enter did not finalize Area polygon (${badgesBeforeArea} -> ${badgesAfterArea}, finishBtnGone=${finishBtnGone})`
    );

    // Capture Screenshot #1: compact text selection toolbar + crisp CAD distance badge
    await evalJs(`document.querySelector('[data-tool="mode-view"]').click()`);
    await sleep(100);
    const shot1Stage = await evalJs(`(() => { const r = document.querySelector('.page-stage').getBoundingClientRect(); return { left: r.left, top: r.top, w: r.width, h: r.height }; })()`);
    await mouseMove(shot1Stage.left + shot1Stage.w * 0.14, shot1Stage.top + shot1Stage.h * 0.17, 0);
    await mouseDown(shot1Stage.left + shot1Stage.w * 0.14, shot1Stage.top + shot1Stage.h * 0.17);
    await mouseMove(shot1Stage.left + shot1Stage.w * 0.35, shot1Stage.top + shot1Stage.h * 0.18, 1);
    await mouseUp(shot1Stage.left + shot1Stage.w * 0.35, shot1Stage.top + shot1Stage.h * 0.18);
    await sleep(150);
    await captureShot("e2e-shot-1-sel-cad.png");
    console.log("SUITE 17 PASS: CAD Calibration, Crisp Distance Badge & Burn to PDF");

    // =========================================================================
    // SUITE 18: Compress PDF (< X Options + On-Demand Custom Bar + Audit)
    // =========================================================================
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-ribbon-tab="page"]').click()`); // Page tab
    await sleep(80);
    await evalJs(`document.querySelector('[data-ribbon-tab="document"]').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="compress"]').click()`); // Compress PDF
    await sleep(140);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'audit_pdf_space')`), "Suite 18: audit_pdf_space not called");
    assert(await evalJs(`!!document.querySelector('[data-tool="compress-audit-card"]')`), "Suite 18: compress-audit-card missing");
    assert(!(await evalJs(`!!document.querySelector('[data-tool="compress-custom-bar"]')`)), "Suite 18: custom bar should be hidden until Custom clicked");
    assert(!(await evalJs(`new RegExp("${viRe}").test(document.querySelector('.modal-card')?.innerText || '')`)), "Suite 18: VI leak in EN compress modal");

    // Pick fixed < 1 MB option and execute
    await evalJs(`document.querySelector('[data-tool="compress-chip"][data-chip="1 MB"]').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('.modal-foot .primary-btn').click()`);
    await sleep(160);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'compress_pdf_advanced' && c.args.req?.mode === 'target_size' && c.args.req?.target_bytes === 1048576)`),
      "Suite 18: compress_pdf_advanced (< 1 MB = 1048576) not called"
    );

    // Re-open Compress PDF, click Custom to reveal custom bar, and enter 750 KB
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-ribbon-tab="document"]').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="compress"]').click()`);
    await sleep(140);
    await evalJs(`document.querySelector('[data-tool="compress-chip-custom"]').click()`);
    await sleep(80);
    assert(await evalJs(`!!document.querySelector('[data-tool="compress-custom-bar"]')`), "Suite 18: custom bar did not appear after clicking Custom");
    await evalJs(`(() => {
      const sel = document.querySelector('[data-tool="compress-target-unit"]');
      const selSet = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set;
      selSet.call(sel, 'KB');
      sel.dispatchEvent(new Event('change', { bubbles: true }));
      const inp = document.querySelector('[data-tool="compress-target-value"]');
      const inpSet = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      inpSet.call(inp, '750');
      inp.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(60);
    assert(!(await evalJs(`new RegExp("${viRe}").test(document.querySelector('.modal-card')?.innerText || '')`)), "Suite 18: VI leak in EN custom compress modal");
    await evalJs(`document.querySelector('.modal-foot .primary-btn').click()`);
    await sleep(160);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'compress_pdf_advanced' && c.args.req?.mode === 'target_size' && c.args.req?.target_bytes === 768000)`),
      "Suite 18: compress_pdf_advanced (custom 750 KB = 768000) not called"
    );
    console.log("SUITE 18 PASS: Compress PDF (< X Fixed + Custom On-Demand)");

    // =========================================================================
    // SUITE 19: High-Zoom (>200%) Viewport Tile & Scanned-Page Edit-Text Guard
    // =========================================================================
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-ribbon-tab="home"]').click()`); // Home tab
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="zoom-100"]').click()`); // 100%
    await sleep(120);
    // Zoom in to > 200% (8 clicks of +15% => 220%)
    for (let i = 0; i < 8; i++) {
      await evalJs(`document.querySelector('[data-tool="zoom-in"]').click()`);
      await sleep(35);
    }
    for (let w = 0; w < 20; w++) {
      await sleep(100);
      if (await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'render_page_tile') && !!document.querySelector('.page-hi-tile')`)) {
        break;
      }
    }
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'render_page_tile')`), "Suite 19: render_page_tile not called at >200% zoom");
    assert(await evalJs(`!!document.querySelector('.page-hi-tile')`), "Suite 19: .page-hi-tile overlay missing at >200% zoom");
    // Reset to 100% and verify tile clears
    await evalJs(`document.querySelector('[data-tool="zoom-100"]').click()`);
    await sleep(150);
    assert(!(await evalJs(`!!document.querySelector('.page-hi-tile')`)), "Suite 19: .page-hi-tile did not clear at 100%");

    // Switch to page 2 (which has 0 editable text objects in mock) and enter Edit Text -> scanned-page banner visible
    await evalJs(`(() => {
      const inp = document.querySelector('.status-page-input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(inp, '2');
      inp.dispatchEvent(new Event('input', { bubbles: true }));
      inp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    })()`);
    await sleep(150);
    await evalJs(`document.querySelector('[data-ribbon-tab="edit"]').click()`); // Edit tab
    await sleep(80);
    await evalJs(`document.querySelector('[data-tool="edit-text"]').click()`); // Edit Text
    await sleep(150);
    assert((await evalJs(`document.querySelectorAll('.obj-box').length`)) === 0, "Suite 19: Expected 0 editable text boxes on scanned/no-text page");
    assert(await evalJs(`!!document.querySelector('.canvas-mode-banner')`), "Suite 19: Scanned-page banner missing in Edit Text mode");
    const bannerEn = await evalJs(`(() => {
      const b = document.querySelector('.canvas-mode-banner');
      return {
        span: b?.querySelector('span')?.textContent?.trim(),
        btn: b?.querySelector('button')?.textContent?.trim(),
        btnCount: b?.querySelectorAll('button').length ?? 0,
      };
    })()`);
    assert(
      bannerEn.span === "This page is an image, so its text cannot be edited." &&
        bannerEn.btn === "Select text to copy" &&
        bannerEn.btnCount === 1,
      `Suite 19: Unexpected EN banner content: ${JSON.stringify(bannerEn)}`
    );
    // Also check Vietnamese wording in Split Text mode before clicking the banner button
    await evalJs(`document.querySelector('[data-tool="toggle-lang"]').click()`);
    await sleep(80);
    await evalJs(`document.querySelector('[data-tool="split-text"]')?.click()`);
    await sleep(100);
    const bannerVi = await evalJs(`(() => {
      const b = document.querySelector('.canvas-mode-banner');
      return {
        span: b?.querySelector('span')?.textContent?.trim(),
        btn: b?.querySelector('button')?.textContent?.trim(),
      };
    })()`);
    assert(
      bannerVi.span === "Trang này là ảnh, không sửa chữ trực tiếp được." &&
        bannerVi.btn === "Chọn chữ để copy",
      `Suite 19: Unexpected VI banner content in Split Text: ${JSON.stringify(bannerVi)}`
    );
    // Restore EN and return to Edit Text, then click the banner button with a real mouse click
    await evalJs(`document.querySelector('[data-tool="toggle-lang"]').click()`);
    await sleep(80);
    await evalJs(`document.querySelector('[data-tool="edit-text"]').click()`);
    await sleep(100);
    // A real click: the banner lets the pointer through to the page, its button must not.
    const selBtn = await evalJs(`(() => {
      const r = document.querySelector('.canvas-mode-banner button').getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
    })()`);
    await mouseDown(selBtn.x, selBtn.y);
    await mouseUp(selBtn.x, selBtn.y);
    await sleep(200);
    assert(
      await evalJs(`document.querySelector('[data-tool="mode-view"]')?.classList.contains('active')`),
      "Suite 19: clicking the banner's Select text button did not switch to Select mode"
    );
    assert(
      !(await evalJs(`!!document.querySelector('[data-tool="ocr-lang-select"]')`)),
      "Suite 19: banner button must NOT open the OCR window"
    );
    assert(
      !(await evalJs(`!!document.querySelector('.canvas-mode-banner')`)),
      "Suite 19: banner did not disappear after switching to Select mode"
    );
    console.log("SUITE 19 PASS: High-Zoom (>200%) Viewport Tile & Scanned-Page Guard");
    if (process.env.E2E_STOP_AFTER === "19") return;

    // =========================================================================
    // SUITE 20: Persistent Hand & Select Modes on All Ribbon Tabs, Toggle-Off, Esc, Drag-to-Pan & File Backstage
    // =========================================================================
    // Switch back to Doc 1 (20 pages) so vertical scrolling has ample room for Hand pan
    await evalJs(`document.querySelectorAll('.doc-tab')[0].click()`);
    await sleep(150);
    await evalJs(`(() => {
      const inp = document.querySelector('.status-page-input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(inp, '1');
      inp.dispatchEvent(new Event('input', { bubbles: true }));
      inp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    })()`);
    await sleep(150);

    // 1. Verify Hand & Select are the first two .tool-btn buttons on EVERY SINGLE ribbon tab (0..5)
    for (let ti = 0; ti < 6; ti++) {
      await evalJs(`document.querySelectorAll('.ribbon-tab-btn')[${ti}].click()`);
      await sleep(60);
      const firstTwo = await evalJs(`Array.from(document.querySelectorAll('.ribbon-bar .tool-btn')).slice(0, 2).map(b => b.getAttribute('data-tool'))`);
      assert(firstTwo[0] === "mode-hand" && firstTwo[1] === "mode-view", `Suite 20: Tab ${ti} missing persistent [mode-hand, mode-view], got ${JSON.stringify(firstTwo)}`);
    }

    // 2. On Edit tab: enter Edit Object -> click Select right on Edit tab to exit without leaving Edit tab
    await evalJs(`document.querySelector('[data-ribbon-tab="edit"]').click()`);
    await sleep(80);
    await evalJs(`document.querySelector('[data-tool="edit-object"]').click()`);
    await sleep(120);
    assert(await evalJs(`document.querySelector('[data-tool="edit-object"]').classList.contains('active')`), "Suite 20: Edit Object did not activate");
    await evalJs(`document.querySelector('[data-tool="mode-view"]').click()`);
    await sleep(100);
    assert(await evalJs(`document.querySelector('[data-tool="mode-view"]').classList.contains('active') && document.querySelectorAll('.obj-box').length === 0`), "Suite 20: Clicking Select on Edit tab did not exit Edit Object");

    // 3. Toggle-off: clicking active Edit Text button a second time returns to Select (mode-view)
    await evalJs(`document.querySelector('[data-tool="edit-text"]').click()`);
    await sleep(80);
    assert(await evalJs(`document.querySelector('[data-tool="edit-text"]').classList.contains('active')`), "Suite 20: Edit Text did not activate");
    await evalJs(`document.querySelector('[data-tool="edit-text"]').click()`);
    await sleep(80);
    assert(await evalJs(`document.querySelector('[data-tool="mode-view"]').classList.contains('active')`), "Suite 20: Second click on Edit Text did not toggle back to Select");

    // 4. Escape key exits Edit Object back to Select
    await evalJs(`document.querySelector('[data-tool="edit-object"]').click()`);
    await sleep(80);
    await keyPress("Escape", "Escape");
    await sleep(80);
    assert(await evalJs(`document.querySelector('[data-tool="mode-view"]').classList.contains('active')`), "Suite 20: Escape did not return from Edit Object to Select");

    // 5. Hand drag-to-pan right from Edit tab
    await evalJs(`document.querySelector('[data-tool="mode-hand"]').click()`);
    await sleep(80);
    assert(await evalJs(`document.querySelector('.canvas-viewport').classList.contains('hand-mode')`), "Suite 20: Hand mode class missing");
    const panBefore = await evalJs(`document.querySelector('.canvas-viewport').scrollTop`);
    const panPt = await evalJs(`(() => { const r = document.querySelector('.canvas-viewport').getBoundingClientRect(); return { x: r.left + r.width * 0.5, y: r.top + r.height * 0.6 }; })()`);
    await mouseMove(panPt.x, panPt.y, 0);
    await mouseDown(panPt.x, panPt.y);
    await mouseMove(panPt.x, panPt.y - 180, 1);
    await mouseUp(panPt.x, panPt.y - 180);
    await sleep(120);
    const panAfter = await evalJs(`document.querySelector('.canvas-viewport').scrollTop`);
    assert(panAfter - panBefore > 100, `Suite 20: Hand drag-to-pan did not scroll viewport (before=${panBefore}, after=${panAfter})`);

    // 6. File Backstage open & Escape close + Start tab without tool cards
    await evalJs(`document.querySelector('[data-tool="file-tab"]').click()`);
    await sleep(100);
    assert(await evalJs(`!!document.querySelector('.file-backstage')`), "Suite 20: File Backstage did not open");
    await keyPress("Escape", "Escape");
    await sleep(80);
    assert(!(await evalJs(`!!document.querySelector('.file-backstage')`)), "Suite 20: Escape did not close File Backstage");

    await evalJs(`document.querySelector('.start-tab-btn').click()`);
    await sleep(100);
    const startTab = await evalJs(`({
      buttons: Array.from(document.querySelectorAll('.welcome-actions button')).map(b => b.textContent.trim()),
      lines: Array.from(document.querySelectorAll('.welcome-actions button')).map(b => { const r = document.createRange(); r.selectNodeContents(b); return new Set(Array.from(r.getClientRects()).map(c => Math.round(c.top))).size; }),
      cards: document.querySelectorAll('.wizard-card').length,
    })`);
    assert(
      startTab.cards === 0 && startTab.buttons.length === 3 && startTab.lines.every(n => n === 1),
      `Suite 20: Start tab must show three one-line buttons and no tool cards: ${JSON.stringify(startTab)}`
    );
    await evalJs(`document.querySelector('.doc-tab').click()`);
    await sleep(100);
    console.log("SUITE 20 PASS: Persistent Hand/Select on all 6 tabs, toggle-off, Esc, Hand pan, File Backstage & Start tab");

    // =========================================================================
    // SUITE 21: 2-Column Print Preview, Backstage Save As Variant & Protect & Sign (Sign/Verify/Redact)
    // =========================================================================
    // 1. 2-Column Print Preview Modal
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-tool="qat-print"]').click()`);
    await sleep(220);
    assert(await evalJs(`!!document.querySelector('.print-modal-card .print-modal-grid')`), "Suite 21: 2-column PrintModal missing");
    await evalJs(`(() => {
      const inp = document.querySelector('[data-tool="print-custom-input"]');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(inp, '1, 3-5');
      inp.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(80);
    await evalJs(`document.querySelector('[data-tool="print-grayscale"]').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="print-duplex-toggle"]').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="print-flip-short"]').click()`);
    await sleep(220);
    const previewInfo = await evalJs(`(() => {
      const img = document.querySelector('img[data-tool="print-preview-img"]');
      const r = img ? img.getBoundingClientRect() : null;
      return { ok: !!(img && img.complete && img.naturalWidth > 0 && r && r.width > 0 && r.height > 0), w: r?.width || 0, h: r?.height || 0 };
    })()`);
    assert(previewInfo.ok, `Suite 21: PrintModal live preview <img> not loaded: ${JSON.stringify(previewInfo)}`);
    await captureShot("e2e-shot-2-print-modal.png");
    await evalJs(`document.querySelector('.modal-foot .primary-btn').click()`);
    await sleep(160);
    const printCall = await evalJs(`window.__E2E_CALLS__.find(c => c.cmd === 'print_doc')`);
    assert(
      printCall &&
        printCall.args?.cfg?.grayscale === true &&
        printCall.args?.cfg?.duplex === "short_edge" &&
        JSON.stringify(printCall.args?.cfg?.pages) === JSON.stringify([0, 2, 3, 4]) &&
        typeof printCall.args?.cfg?.scale_mode === "string" &&
        typeof printCall.args?.cfg?.orientation === "string",
      `Suite 21: print_doc missing extended PrintConfig/duplex: ${JSON.stringify(printCall)}`
    );

    // 2. File Backstage Save As Variant (Flattened PDF)
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-tool="file-tab"]').click()`);
    await sleep(100);
    await evalJs(`document.querySelector('[data-tool="backstage-save-as"]').click()`);
    await sleep(100);
    await evalJs(`document.querySelector('[data-variant="flattened"]').click()`);
    await sleep(100);
    await captureShot("e2e-shot-3-backstage-saveas.png");
    await evalJs(`document.querySelector('[data-tool="backstage-save-variant"]').click()`);
    await sleep(160);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'save_doc_variant' && c.args.flattenAll === true)`),
      "Suite 21: save_doc_variant (Flattened PDF) not called"
    );

    // 3. 6th Tab Protect & Sign: Digital Sign -> Verify Signatures -> Interactive Redaction
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-ribbon-tab="protect"]').click()`); // Protect & Sign
    await sleep(100);
    await evalJs(`document.querySelector('[data-tool="digital-sign"]').click()`);
    await sleep(160);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'list_signing_certs')`), "Suite 21: list_signing_certs not called");
    await evalJs(`document.querySelector('[data-tool="sign-submit"]').click()`);
    await sleep(180);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'sign_pdf')`), "Suite 21: sign_pdf not called");

    await evalJs(`document.querySelector('[data-tool="verify-sig"]').click()`);
    await sleep(160);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'verify_pdf_signatures')`), "Suite 21: verify_pdf_signatures not called");
    assert(await evalJs(`!!document.querySelector('.sig-status-card.valid')`), "Suite 21: .sig-status-card.valid not rendered");
    await evalJs(`document.querySelector('.modal-foot .primary-btn').click()`);
    await sleep(100);

    // Interactive Redaction
    await evalJs(`document.querySelector('[data-tool="mode-redact"]').click()`);
    await sleep(120);
    const redactStage = await evalJs(`(() => { const r = document.querySelector('.page-stage').getBoundingClientRect(); return { left: r.left, top: r.top, w: r.width, h: r.height }; })()`);
    await mouseMove(redactStage.left + redactStage.w * 0.2, redactStage.top + 180, 0);
    await mouseDown(redactStage.left + redactStage.w * 0.2, redactStage.top + 180);
    await mouseMove(redactStage.left + redactStage.w * 0.55, redactStage.top + 240, 1);
    await mouseUp(redactStage.left + redactStage.w * 0.55, redactStage.top + 240);
    await sleep(140);
    assert((await evalJs(`document.querySelectorAll('.redact-box').length`)) >= 1, "Suite 21: .redact-box overlay missing after drag");
    await evalJs(`document.querySelector('.sidebar-right .danger-btn').click()`); // Apply Redactions
    await sleep(160);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'apply_redactions')`), "Suite 21: apply_redactions not called");

    // Multi-page redaction partial failure: page 1 succeeds, page 2 fails with REDACT_NESTED ->
    // doc must update for page 1, only page 2 pending mark stays, and error toast appears.
    await evalJs(`window.__E2E_CALLS__ = []`);
    await mouseMove(redactStage.left + redactStage.w * 0.2, redactStage.top + 140, 0);
    await mouseDown(redactStage.left + redactStage.w * 0.2, redactStage.top + 140);
    await mouseMove(redactStage.left + redactStage.w * 0.45, redactStage.top + 180, 1);
    await mouseUp(redactStage.left + redactStage.w * 0.45, redactStage.top + 180);
    await sleep(100);
    // Go to page 2 and draw a second redaction mark there
    await evalJs(`(() => {
      const inp = document.querySelector('.status-page-input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(inp, '2');
      inp.dispatchEvent(new Event('input', { bubbles: true }));
      inp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      inp.blur();
    })()`);
    await sleep(160);
    const redactStageP2 = await evalJs(`(() => {
      const stages = document.querySelectorAll('.page-stage');
      const s = stages[1] || stages[0];
      const vp = document.querySelector('.canvas-viewport').getBoundingClientRect();
      const r = s.getBoundingClientRect();
      const top = Math.max(vp.top + 20, r.top + 20);
      return { left: r.left, top, w: r.width };
    })()`);
    await mouseMove(redactStageP2.left + redactStageP2.w * 0.2, redactStageP2.top + 40, 0);
    await mouseDown(redactStageP2.left + redactStageP2.w * 0.2, redactStageP2.top + 40);
    await mouseMove(redactStageP2.left + redactStageP2.w * 0.45, redactStageP2.top + 80, 1);
    await mouseUp(redactStageP2.left + redactStageP2.w * 0.45, redactStageP2.top + 80);
    await sleep(120);
    await evalJs(`window.__E2E_REDACT_FAIL_PAGE__ = 1`);
    await evalJs(`document.querySelector('.sidebar-right .danger-btn').click()`);
    await sleep(220);
    const partialRedactCheck = await evalJs(`(() => {
      const calls = window.__E2E_CALLS__.filter(c => c.cmd === 'apply_redactions').map(c => c.args.pageIndex);
      const remaining = document.querySelectorAll('.redact-box').length;
      const toast = document.querySelector('.toast')?.textContent?.trim() || '';
      return { calls, remaining, toast };
    })()`);
    assert(
      partialRedactCheck.calls.includes(0) &&
        partialRedactCheck.calls.includes(1) &&
        partialRedactCheck.remaining === 1 &&
        partialRedactCheck.toast.includes("2"),
      `Suite 21: Multi-page partial redaction failure handling broken: ${JSON.stringify(partialRedactCheck)}`
    );
    // Clean up remaining pending mark and return to page 1
    await evalJs(`Array.from(document.querySelectorAll('.sidebar-right button')).find(b => b.textContent?.includes('Clear') || b.textContent?.includes('Xóa'))?.click()`);
    await evalJs(`(() => {
      const inp = document.querySelector('.status-page-input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(inp, '1');
      inp.dispatchEvent(new Event('input', { bubbles: true }));
      inp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      inp.blur();
    })()`);
    await keyPress("Escape", "Escape");
    await sleep(100);
    console.log("SUITE 21 PASS: 2-Column Print Preview, Backstage Save As Variant & Protect/Sign/Redact");

    // =========================================================================
    // SUITE 22: Quick OCR, Reflow Paragraph Editing, Reflow Reader & Explorer Preview
    // =========================================================================
    // 1. Quick OCR modal
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-ribbon-tab="home"]').click()`); // Home tab
    await sleep(80);
    await evalJs(`document.querySelector('[data-tool="open-ocr"]').click()`);
    await sleep(140);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'list_ocr_languages')`), "Suite 22: list_ocr_languages not called");
    await evalJs(`document.querySelector('.modal-foot .primary-btn').click()`);
    await sleep(180);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'ocr_pages')`), "Suite 22: ocr_pages not called");
    assert(await evalJs(`(document.querySelector('.ocr-result-box')?.textContent || '').includes('RUSTPDF OCR RECOGNIZED TEXT')`), "Suite 22: .ocr-result-box text missing");
    await evalJs(`document.querySelector('.modal-foot .secondary-btn').click()`);
    await sleep(80);

    // 2. Reflow Paragraph Editing (edit-paragraph -> .para-box -> replace_paragraph_text with push_below)
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-ribbon-tab="edit"]').click()`); // Edit tab
    await sleep(80);
    await evalJs(`document.querySelector('[data-tool="edit-paragraph"]').click()`);
    await sleep(160);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'list_page_paragraphs')`), "Suite 22: list_page_paragraphs not called");
    assert((await evalJs(`document.querySelectorAll('.para-box').length`)) >= 1, "Suite 22: .para-box overlay missing");
    await evalJs(`document.querySelector('.para-box').click()`);
    await sleep(100);
    await evalJs(`(() => {
      const ta = document.querySelector('.floating-text-editor textarea');
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set;
      setter.call(ta, 'Reflowed paragraph with auto-wrap and push-below.');
      ta.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(60);
    await evalJs(`document.querySelector('.floating-text-editor .primary-btn').click()`);
    await sleep(160);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'replace_paragraph_text' && c.args.req?.push_below === true)`),
      "Suite 22: replace_paragraph_text with push_below=true not called"
    );

    // 3. Reflow responsive reader
    await evalJs(`document.querySelector('[data-ribbon-tab="home"]').click()`); // Home tab
    await sleep(80);
    await evalJs(`document.querySelector('[data-tool="toggle-reflow"]').click()`);
    await sleep(140);
    assert(await evalJs(`!!document.querySelector('.reflow-reader-view')`), "Suite 22: .reflow-reader-view did not open");
    await evalJs(`document.querySelector('.reflow-reader-bar .primary-btn').click()`);
    await sleep(100);
    assert(!(await evalJs(`!!document.querySelector('.reflow-reader-view')`)), "Suite 22: .reflow-reader-view did not exit");

    // 4. File Backstage Default PDF Reader & Explorer Preview registration toggle
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-tool="file-tab"]').click()`);
    await sleep(80);
    await evalJs(`document.querySelector('[data-tool="backstage-explorer"]').click()`);
    await sleep(140);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'get_shell_preview_status')`), "Suite 22: get_shell_preview_status not called");
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'get_default_pdf_status')`), "Suite 22: get_default_pdf_status not called");
    assert(await evalJs(`!!document.querySelector('.explorer-preview-card')`), "Suite 22: .explorer-preview-card missing");
    await evalJs(`document.querySelector('[data-tool="set-default-pdf-btn"]').click()`);
    await sleep(140);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'set_default_pdf_app') && !!document.querySelector('[data-tool="default-pdf-badge"].valid')`),
      "Suite 22: set_default_pdf_app not called or active default badge missing"
    );
    await evalJs(`document.querySelector('[data-tool="toggle-explorer-preview"]').click()`);
    await sleep(140);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'set_shell_preview_registered' && c.args.enable === true)`),
      "Suite 22: set_shell_preview_registered(true) not called"
    );
    await evalJs(`document.querySelector('[data-tool="backstage-back"]').click()`);
    await sleep(80);

    assert(exceptions.length === 0, `Suite 22: Uncaught JS exceptions detected: ${JSON.stringify(exceptions)}`);
    console.log("SUITE 22 PASS: Quick OCR, Reflow Paragraph Editing, Reflow Reader, Default PDF & Explorer Preview");

    }
    if (await startPart("23-31")) {
    await evalJs(`window.dispatchEvent(new CustomEvent('rustpdf:open-external-files', { detail: ['C:\\\\Temp\\\\Sample_A.pdf', 'C:\\\\Temp\\\\Sample_B.pdf'] }))`);
    assert(await waitForCond(`document.querySelectorAll('.doc-tab').length === 2`, 3000, 25), "Suite 23: two files did not open");
    await evalJs(`document.querySelectorAll('.header-actions button')[1].click()`);
    // =========================================================================
    // SUITE 23: Long-Filename Tab Ellipsis (0 Scrollbars), Duplicate-Open, Unsaved Close & Multi-Tab Exit
    // =========================================================================
    // 1. Open very long filename and assert zero scrollbars + clean ellipsis alignment
    await evalJs(`window.__NEXT_PICK_PDF__ = "C:\\\\Temp\\\\Luat-47-2026-QH16-Quoc-hoi-Khoa-16-Ban-chinh-thuc-rat-dai.pdf"`);
    await evalJs(`document.querySelector('[data-tool="qat-open"]').click()`);
    await sleep(220);
    const tabMetrics = await evalJs(`(() => {
      const bar = document.querySelector('.doc-tabs-bar');
      const wrap = document.querySelector('.doc-tabs');
      const active = document.querySelector('.doc-tab.active');
      const title = active?.querySelector('.doc-tab-title');
      const barRect = bar.getBoundingClientRect();
      const activeRect = active.getBoundingClientRect();
      const titleRect = title.getBoundingClientRect();
      const cs = getComputedStyle(title);
      return {
        tabCount: document.querySelectorAll('.doc-tab').length,
        wrapScrollH: wrap.scrollHeight,
        wrapClientH: wrap.clientHeight,
        wrapOffsetH: wrap.offsetHeight,
        wrapOffsetW: wrap.offsetWidth,
        wrapClientW: wrap.clientWidth,
        activeW: activeRect.width,
        activeH: activeRect.height,
        textOverflow: cs.textOverflow,
        titleScrollW: title.scrollWidth,
        titleClientW: title.clientWidth,
        titleTop: titleRect.top,
        titleBottom: titleRect.bottom,
        barTop: barRect.top,
        barBottom: barRect.bottom,
      };
    })()`);
    assert(
      tabMetrics.wrapScrollH <= tabMetrics.wrapClientH &&
        tabMetrics.wrapOffsetH === tabMetrics.wrapClientH &&
        tabMetrics.wrapOffsetW === tabMetrics.wrapClientW,
      `Suite 23: .doc-tabs spawned unexpected scrollbars: ${JSON.stringify(tabMetrics)}`
    );
    assert(
      tabMetrics.activeW <= 211 && tabMetrics.activeH >= 26,
      `Suite 23: Active .doc-tab geometry invalid: ${JSON.stringify(tabMetrics)}`
    );
    assert(
      tabMetrics.textOverflow === "ellipsis" &&
        tabMetrics.titleScrollW > tabMetrics.titleClientW &&
        tabMetrics.titleTop >= tabMetrics.barTop + 3 &&
        tabMetrics.titleBottom <= tabMetrics.barBottom,
      `Suite 23: Long filename title did not truncate cleanly inside tab bar: ${JSON.stringify(tabMetrics)}`
    );

    // 2. Duplicate-open warning on dirty file (make active long-named tab dirty -> re-open -> prompt -> Switch)
    await evalJs(`document.querySelector('[data-ribbon-tab="home"]').click()`); // Home tab
    await sleep(80);
    await evalJs(`document.querySelector('[data-ribbon-tab="page"]').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="rotate-right"]').click()`);
    await sleep(160);
    const countBeforeDup = await evalJs(`document.querySelectorAll('.doc-tab').length`);
    await evalJs(`document.querySelector('[data-tool="qat-open"]').click()`);
    await sleep(180);
    assert(
      await evalJs(`!!document.querySelector('[data-tool="dup-open-modal"]')`),
      "Suite 23: Duplicate-open modal did not appear when re-opening dirty open PDF"
    );
    await evalJs(`document.querySelector('[data-tool="dup-switch"]').click()`);
    await sleep(100);
    assert(
      !(await evalJs(`!!document.querySelector('[data-tool="dup-open-modal"]')`)) &&
        (await evalJs(`document.querySelectorAll('.doc-tab').length`)) === countBeforeDup,
      "Suite 23: Switch to open tab did not close modal or altered tab count"
    );

    // 3. Unsaved-changes close warning: Cancel keeps tab open, Save & Close invokes save_doc and closes tab
    await evalJs(`document.querySelector('.doc-tab.active .doc-tab-close').click()`);
    await sleep(120);
    assert(
      await evalJs(`!!document.querySelector('[data-tool="close-confirm-modal"]')`),
      "Suite 23: Unsaved close confirm modal did not open for dirty tab"
    );
    await evalJs(`document.querySelector('[data-tool="confirm-cancel"]').click()`);
    await sleep(100);
    assert(
      !(await evalJs(`!!document.querySelector('[data-tool="close-confirm-modal"]')`)) &&
        (await evalJs(`document.querySelectorAll('.doc-tab').length`)) === countBeforeDup,
      "Suite 23: Cancel on unsaved close modal failed to keep tab open"
    );
    await evalJs(`document.querySelector('.doc-tab.active .doc-tab-close').click()`);
    await sleep(120);
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-tool="confirm-save"]').click()`);
    await sleep(220);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'save_doc')`),
      "Suite 23: Save & Close did not invoke save_doc"
    );
    assert(
      (await evalJs(`document.querySelectorAll('.doc-tab').length`)) === countBeforeDup - 1,
      "Suite 23: Save & Close did not close the dirty tab"
    );

    // 4. Right-click Tab Context Menu & Multi-Tab Window Close prompt
    // Save all remaining open tabs so every tab is clean, then ensure >= 2 clean tabs for multi_clean dialog
    const openCount = await evalJs(`document.querySelectorAll('.doc-tab').length`);
    for (let i = 0; i < openCount; i++) {
      await evalJs(`document.querySelectorAll('.doc-tab')[${i}].click()`);
      await sleep(80);
      await evalJs(`document.querySelector('[data-tool="qat-save"]').click()`);
      await sleep(140);
    }
    if (openCount < 2) {
      await evalJs(`document.querySelector('[data-tool="qat-new"]').click()`);
      await sleep(220);
    }
    const cleanTabCount = await evalJs(`document.querySelectorAll('.doc-tab').length`);
    assert(cleanTabCount >= 2, `Suite 23: Expected >= 2 clean tabs, got ${cleanTabCount}`);

    // Closing the window with an unsaved tab: first the tabs question, then the unsaved one. Ticking
    // "always close all" skips the first question from then on, never the second.
    const closeModal = `document.querySelector('[data-tool="close-confirm-modal"]')`;
    const askedFor = () =>
      evalJs(`${closeModal} ? (${closeModal}.querySelector('[data-tool="confirm-save"]') ? 'unsaved' : 'tabs') : 'none'`);
    const requestClose = async () => {
      await evalJs(`window.dispatchEvent(new CustomEvent('rustpdf:close-requested'))`);
      await sleep(100);
    };
    const clickTool = async (tool) => {
      await evalJs(`document.querySelector('[data-tool="${tool}"]').click()`);
      await sleep(100);
    };
    await evalJs(`document.querySelector('[data-ribbon-tab="page"]').click()`);
    await sleep(60);
    await clickTool("rotate-right");
    await sleep(100);
    await requestClose();
    assert((await askedFor()) === "tabs", `Suite 23: closing the window must first ask about the tabs, got ${await askedFor()}`);
    await captureShot("close-1-tabs.png");
    await clickTool("confirm-close-current");
    assert((await askedFor()) === "unsaved", "Suite 23: closing the current unsaved tab must ask to save it");
    await captureShot("close-2-unsaved.png");
    await clickTool("confirm-cancel");
    await requestClose();
    await clickTool("always-close-all-chk");
    assert(
      await evalJs(`document.querySelector('[data-tool="confirm-close-current"]').disabled`),
      "Suite 23: Close Current Tab must be off while 'always close all' is ticked"
    );
    await evalJs(`window.__E2E_CALLS__ = []`);
    await clickTool("confirm-close-all");
    assert((await askedFor()) === "unsaved", "Suite 23: closing all tabs must still ask about unsaved changes");
    await clickTool("confirm-cancel");
    await requestClose();
    assert((await askedFor()) === "unsaved", "Suite 23: 'always close all' must skip the tabs question only");
    await clickTool("confirm-cancel");
    assert(
      (await evalJs(`document.querySelectorAll('.doc-tab').length`)) === cleanTabCount &&
        !(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'force_exit_app' || c.cmd === 'close_doc')`)),
      "Suite 23: Cancel must keep every tab open"
    );
    await evalJs(`(() => {
      const r = document.querySelector('.doc-tab.active').getBoundingClientRect();
      document.querySelector('.doc-tab.active').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 10 }));
    })()`);
    await sleep(100);
    await clickTool("ctx-always-close-all");
    await requestClose();
    assert((await askedFor()) === "tabs", "Suite 23: the tab menu must bring the tabs question back");
    await clickTool("confirm-cancel");
    await clickTool("qat-save");

    await evalJs(`(() => {
      const tab = document.querySelector('.doc-tab.active');
      const r = tab.getBoundingClientRect();
      tab.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 10 }));
    })()`);
    await sleep(100);
    assert(
      await evalJs(`!!document.querySelector('.tab-context-menu [data-tool="ctx-close-all"]')`),
      "Suite 23: Right-click tab context menu missing [data-tool='ctx-close-all']"
    );
    await evalJs(`window.dispatchEvent(new MouseEvent('click', { bubbles: true }))`);
    await sleep(80);
    assert(!(await evalJs(`!!document.querySelector('.tab-context-menu')`)), "Suite 23: Tab context menu did not dismiss on outside click");

    await evalJs(`window.dispatchEvent(new CustomEvent('rustpdf:close-requested'))`);
    await sleep(120);
    assert(
      await evalJs(`!!document.querySelector('[data-tool="close-confirm-modal"] [data-tool="confirm-close-current"]')`),
      "Suite 23: Multi-tab window close modal missing Close Current Tab button"
    );
    await evalJs(`document.querySelector('[data-tool="confirm-close-current"]').click()`);
    await sleep(180);
    assert(
      !(await evalJs(`!!document.querySelector('[data-tool="close-confirm-modal"]')`)) &&
        (await evalJs(`document.querySelectorAll('.doc-tab').length`)) === cleanTabCount - 1,
      "Suite 23: Close Current Tab did not close modal or decrement tab count"
    );

    assert(exceptions.length === 0, `Suite 23: Uncaught JS exceptions detected: ${JSON.stringify(exceptions)}`);
    console.log("SUITE 23 PASS: Tab Ellipsis (0 Scrollbars), Duplicate-Open, Unsaved Close, Tab Context Menu & Multi-Tab Exit");

    // =========================================================================
    // SUITE 24: No-Color Fill/Stroke, Shape Text & 2D Alignment (Left/Center/Right x Top/Middle/Bottom)
    // =========================================================================
    await evalJs(`document.querySelector('[data-ribbon-tab="edit"]').click()`); // Edit tab
    await sleep(80);
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-tool="insert-rect"]').click()`);
    await sleep(220);
    assert(
      await evalJs(`!!document.querySelector('[data-tool="toggle-no-fill"].active')`),
      "Suite 24: Newly inserted shape should default to No-Color Fill active"
    );

    // Toggle Fill ON then back to No Color (alpha=0)
    await evalJs(`document.querySelector('[data-tool="toggle-no-fill"]').click()`);
    await sleep(140);
    await evalJs(`document.querySelector('[data-tool="toggle-no-fill"]').click()`);
    await sleep(160);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'set_object_style' && c.args.fillRgba && c.args.fillRgba[3] === 0)`),
      "Suite 24: toggle-no-fill did not invoke set_object_style with fillRgba[3] === 0"
    );

    // Toggle Stroke to No Color (alpha=0) then restore
    await evalJs(`document.querySelector('[data-tool="toggle-no-stroke"]').click()`);
    await sleep(160);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'set_object_style' && c.args.strokeRgba && c.args.strokeRgba[3] === 0) && !!document.querySelector('[data-tool="toggle-no-stroke"].active')`),
      "Suite 24: toggle-no-stroke did not set strokeRgba[3] === 0"
    );
    await evalJs(`document.querySelector('[data-tool="toggle-no-stroke"]').click()`);
    await sleep(160);

    // Write Vietnamese multi-line text inside the shape (default center / middle)
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`(() => {
      const ta = document.querySelector('[data-tool="shape-text-input"]');
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set;
      setter.call(ta, 'Khung tiêu đề\\nCăn giữa 2 chiều');
      ta.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="shape-text-apply"]').click()`);
    await sleep(180);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'set_shape_text' && c.args.spec?.h_align === 'center' && c.args.spec?.v_align === 'middle' && c.args.spec?.text.includes('Khung tiêu đề'))`),
      "Suite 24: shape-text-apply did not call set_shape_text with center/middle"
    );

    // Live 2D alignment switches: Right + Bottom
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-tool="shape-halign-right"]').click()`);
    await sleep(160);
    await evalJs(`document.querySelector('[data-tool="shape-valign-bottom"]').click()`);
    await sleep(160);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'set_shape_text' && c.args.spec?.h_align === 'right') && window.__E2E_CALLS__.some(c => c.cmd === 'set_shape_text' && c.args.spec?.v_align === 'bottom')`),
      "Suite 24: 2D alignment toggles did not immediately invoke set_shape_text with right/bottom"
    );

    // Double-click selected shape on canvas -> inline floating shape editor opens pre-populated
    await evalJs(`document.querySelector('.obj-box.type-path.selected').dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))`);
    await sleep(120);
    assert(
      await evalJs(`(() => { const ed = document.querySelector('[data-tool="floating-shape-editor"]'); return !!(ed && ed.querySelector('textarea')?.value.includes('Khung tiêu đề')); })()`),
      "Suite 24: Double-clicking shape did not open pre-populated floating-shape-editor"
    );
    await evalJs(`document.querySelector('[data-tool="floating-shape-editor"] .primary-btn').click()`);
    await sleep(140);
    assert(
      !(await evalJs(`!!document.querySelector('[data-tool="floating-shape-editor"]')`)),
      "Suite 24: floating-shape-editor did not close after Apply"
    );

    assert(exceptions.length === 0, `Suite 24: Uncaught JS exceptions detected: ${JSON.stringify(exceptions)}`);
    console.log("SUITE 24 PASS: No-Color Fill/Stroke, Shape Text & 2D Alignment (H/V) + Inline Canvas Editor");

    // =========================================================================
    // SUITE 25: Theme & Language Persistence Across Reload (localStorage + Backend Hydration)
    // =========================================================================
    // Switch to Dark + Vietnamese
    await evalJs(`document.querySelector('[data-tool="toggle-theme"]').click()`);
    await evalJs(`document.querySelector('[data-tool="toggle-lang"]').click()`);
    await sleep(120);
    assert(
      await evalJs(`localStorage.getItem('rustpdf_theme') === 'dark' && localStorage.getItem('rustpdf_lang') === 'vi'`),
      "Suite 25: Theme/Lang not saved to localStorage"
    );

    const reloadAndWaitReady = async () => {
      await evalJs(`window.__E2E_PRE_RELOAD__ = true`);
      await send("Page.reload", { ignoreCache: true });
      let ready = false;
      for (let i = 0; i < 120; i++) {
        await sleep(120);
        try {
          ready = await evalJs(`!window.__E2E_PRE_RELOAD__ && !!document.querySelector('[data-tool="toggle-lang"]')`);
          if (ready) break;
        } catch {
          // Ignore transient execution context destruction during reload
        }
      }
      assert(ready, "Suite 25: Page did not finish reloading");
    };

    // Reload #1: verify Dark + Vietnamese persist across full app restart
    await reloadAndWaitReady();
    await sleep(180);
    assert(
      await evalJs(`document.documentElement.getAttribute('data-theme') === 'dark' && document.documentElement.lang === 'vi' && document.querySelector('[data-tool="toggle-lang"]')?.textContent?.trim() === 'VI'`),
      "Suite 25: Dark + Vietnamese did not persist across reload"
    );

    // Reload #2: simulate cleared WebView2 localStorage while backend preferences.json still holds Dark + VI
    await evalJs(`localStorage.removeItem('rustpdf_theme'); localStorage.removeItem('rustpdf_lang');`);
    await reloadAndWaitReady();
    let hydrated = null;
    for (let i = 0; i < 30; i++) {
      hydrated = await evalJs(`({
        theme: document.documentElement.getAttribute('data-theme'),
        lang: document.documentElement.lang,
        lsTheme: localStorage.getItem('rustpdf_theme'),
        lsLang: localStorage.getItem('rustpdf_lang'),
        backend: localStorage.getItem('__e2e_backend_prefs__'),
      })`);
      if (hydrated.theme === 'dark' && hydrated.lang === 'vi' && hydrated.lsTheme === 'dark' && hydrated.lsLang === 'vi') break;
      await sleep(100);
    }
    assert(
      hydrated && hydrated.theme === 'dark' && hydrated.lang === 'vi' && hydrated.lsTheme === 'dark' && hydrated.lsLang === 'vi',
      `Suite 25: Backend get_user_preferences hydration failed to restore Dark + VI after localStorage wipe: ${JSON.stringify(hydrated)}`
    );

    // Toggle back to Light + English and verify persistence on Reload #3
    await evalJs(`document.querySelector('[data-tool="toggle-theme"]').click()`);
    await evalJs(`document.querySelector('[data-tool="toggle-lang"]').click()`);
    await sleep(120);
    await reloadAndWaitReady();
    await sleep(180);
    assert(
      await evalJs(`document.documentElement.getAttribute('data-theme') === 'light' && document.documentElement.lang === 'en' && document.querySelector('[data-tool="toggle-lang"]')?.textContent?.trim() === 'EN'`),
      "Suite 25: Light + English did not persist across reload"
    );

    assert(exceptions.length === 0, `Suite 25: Uncaught JS exceptions detected: ${JSON.stringify(exceptions)}`);
    console.log("SUITE 25 PASS: Theme (Light/Dark) & Language (EN/VI) Persistence + Backend Hydration");

    // =========================================================================
    // SUITE 26: Interactive Digital Signatures (Banner, Signatures Sidebar Tab, On-Page Hotspot & 0 EN Leaks)
    // =========================================================================
    // After Suite 25 reload we are on the Start screen in default Light + EN; open a document and sign it
    await evalJs(`document.querySelector('[data-tool="qat-open"]').click()`);
    await sleep(250);
    await evalJs(`document.querySelector('[data-ribbon-tab="protect"]').click()`); // Protect & Sign
    await sleep(80);
    await evalJs(`document.querySelector('[data-tool="digital-sign"]').click()`);
    await sleep(120);
    await evalJs(`document.querySelector('[data-tool="sign-submit"]').click()`);
    await sleep(250);

    // 1. Top Signature Status Banner must appear automatically with 0 Vietnamese leaks in EN mode
    assert(
      await evalJs(`!!document.querySelector('[data-tool="sig-banner"].trusted')`),
      "Suite 26: Top .sig-banner.trusted did not appear after signing"
    );
    assert(
      !(await evalJs(`new RegExp("${viRe}").test(document.querySelector('[data-tool="sig-banner"]').innerText)`)),
      "Suite 26: Vietnamese leak in EN signature banner"
    );

    // 2. Clicking Signatures Panel button opens LeftSidebar to the Signatures tab with Issuer CA & Signer
    await evalJs(`document.querySelector('[data-tool="sig-banner-panel"]').click()`);
    await sleep(140);
    const leftMetrics = await evalJs(`(() => {
      const sb = document.querySelector('.sidebar-left').getBoundingClientRect();
      const tabHeights = Array.from(document.querySelectorAll('.sidebar-tab')).map(b => b.getBoundingClientRect().height);
      return { w: sb.width, tabHeights };
    })()`);
    assert(
      leftMetrics.w >= 260 && leftMetrics.tabHeights.every(h => h <= 36),
      `Suite 26: Left sidebar too narrow or tabs wrapped: ${JSON.stringify(leftMetrics)}`
    );
    assert(
      await evalJs(`!!document.querySelector('[data-tool="sidebar-tab-signatures"].active') && !!document.querySelector('[data-tool="sig-sidebar-item"]')`),
      "Suite 26: Signatures sidebar tab or item did not open"
    );
    assert(
      await evalJs(`document.querySelector('[data-tool="signatures-panel-list"]').innerText.includes('FastCA SHA-256 R1')`),
      "Suite 26: Issuer CA missing in Signatures sidebar panel"
    );
    assert(
      !(await evalJs(`new RegExp("${viRe}").test(document.querySelector('[data-tool="signatures-panel-list"]').innerText)`)),
      "Suite 26: Vietnamese leak in EN Signatures sidebar panel"
    );

    // 3. Clicking the on-page signature hotspot opens Verify Signatures modal with detailed certificate info
    assert(
      await evalJs(`!!document.querySelector('[data-tool="sig-hotspot"]')`),
      "Suite 26: On-page [data-tool='sig-hotspot'] overlay missing"
    );
    await evalJs(`document.querySelector('[data-tool="sig-hotspot"]').click()`);
    await sleep(180);
    assert(
      await evalJs(`!!document.querySelector('.sig-status-card.valid.focused') && document.querySelector('.modal-card').innerText.includes('FastCA SHA-256 R1') && document.querySelector('.modal-card').innerText.includes('2025-11-24')`),
      "Suite 26: Clicking on-page signature hotspot did not open focused Verify Signatures modal with CA details"
    );
    assert(
      !(await evalJs(`new RegExp("${viRe}").test(document.querySelector('.modal-card').innerText)`)),
      "Suite 26: Vietnamese leak in EN Verify Signatures modal"
    );
    await evalJs(`document.querySelector('.modal-foot .primary-btn').click()`);
    await sleep(80);

    // 4. Counter-sign incrementally -> banner must remain GREEN (.trusted) & Details shows permitted subsequent signature
    await evalJs(`document.querySelector('[data-tool="digital-sign"]').click()`);
    await sleep(100);
    await evalJs(`document.querySelector('[data-tool="sign-submit"]').click()`);
    await sleep(220);
    assert(
      await evalJs(`!!document.querySelector('[data-tool="sig-banner"].trusted')`),
      "Suite 26: Multi-signature banner turned warning/invalid instead of staying .trusted"
    );
    assert(
      !(await evalJs(`new RegExp("${viRe}").test(document.querySelector('[data-tool="sig-banner"]').innerText)`)),
      "Suite 26: Vietnamese leak in EN multi-signature banner"
    );
    await evalJs(`document.querySelector('[data-tool="sig-banner-details"]').click()`);
    await sleep(160);
    assert(
      await evalJs(`document.querySelectorAll('.sig-status-card.valid').length === 2 && (document.querySelector('.modal-card')?.innerText || '').includes('followed by valid subsequent signature')`),
      "Suite 26: Multi-signature Details modal missing 2 valid cards or subsequent signature note"
    );
    assert(
      !(await evalJs(`new RegExp("${viRe}").test(document.querySelector('.modal-card').innerText)`)),
      "Suite 26: Vietnamese leak in EN multi-signature Details modal"
    );
    await evalJs(`document.querySelector('.modal-foot .primary-btn').click()`);
    await sleep(80);

    assert(exceptions.length === 0, `Suite 26: Uncaught JS exceptions detected: ${JSON.stringify(exceptions)}`);
    console.log("SUITE 26 PASS: Interactive Digital Signatures (Single & Multi-Sig Banner, Sidebar Tab, On-Page Hotspot & 0 EN Leaks)");

    // =========================================================================
    // SUITE 27: Per-Tab Search Isolation, External File Tab-Append, Tab Drag-Reorder, Tear-Off Detach & 288px Sidebar
    // =========================================================================
    // (a) Per-tab search isolation: open Tab B alongside Tab A (from Suite 26)
    await evalJs(`window.__NEXT_PICK_PDF__ = "C:\\\\Temp\\\\TabB_Isolation.pdf"`);
    await evalJs(`document.querySelector('[data-tool="qat-open"]').click()`);
    await sleep(240);
    const twoTabIds = await evalJs(`Array.from(document.querySelectorAll('[data-tool="doc-tab"]')).map(el => el.getAttribute('data-doc-id'))`);
    assert(twoTabIds.length >= 2, `Suite 27: Expected >= 2 open tabs, got ${twoTabIds.length}`);
    const tabAId = twoTabIds[0];
    const tabBId = twoTabIds[1];

    // Switch to Tab A and run a search
    await evalJs(`document.querySelector('[data-tool="doc-tab"][data-doc-id="${tabAId}"]').click()`);
    await sleep(160);
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`(() => {
      const inp = document.querySelector('.qat-search input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(inp, 'keyword');
      inp.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(60);
    await evalJs(`document.querySelector('.qat-search-btn').click()`);
    await sleep(240);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'search_smart' && Array.isArray(c.args.docIds) && c.args.docIds.length === 1 && c.args.docIds[0] === '${tabAId}')`),
      `Suite 27: search_smart was not called exclusively with Tab A docId (${tabAId})`
    );
    assert(
      (await evalJs(`document.querySelectorAll('.search-hl').length`)) > 0 &&
        (await evalJs(`document.querySelector('.qat-search input').value`)) === "keyword",
      "Suite 27: Tab A search highlights or search input query missing"
    );

    // Switch to Tab B -> search input, highlights, and RightInspector search matches must be isolated/empty
    await evalJs(`document.querySelector('[data-tool="doc-tab"][data-doc-id="${tabBId}"]').click()`);
    await sleep(180);
    const tabBSearchState = await evalJs(`({
      q: document.querySelector('.qat-search input')?.value ?? '',
      hl: document.querySelectorAll('.search-hl').length,
      inspectorItems: document.querySelectorAll('.sidebar-right .inspector-list-item').length
    })`);
    assert(
      tabBSearchState.q === "" && tabBSearchState.hl === 0 && tabBSearchState.inspectorItems === 0,
      `Suite 27: Search state leaked into Tab B: ${JSON.stringify(tabBSearchState)}`
    );

    // Switch back to Tab A -> query & highlights restored
    await evalJs(`document.querySelector('[data-tool="doc-tab"][data-doc-id="${tabAId}"]').click()`);
    await sleep(180);
    const tabARestored = await evalJs(`({
      q: document.querySelector('.qat-search input')?.value ?? '',
      hl: document.querySelectorAll('.search-hl').length
    })`);
    assert(
      tabARestored.q === "keyword" && tabARestored.hl > 0,
      `Suite 27: Tab A search query/highlights not restored on switch-back: ${JSON.stringify(tabARestored)}`
    );

    // (b) External file tab-append via rustpdf:open-external-files
    const countBeforeExt = await evalJs(`document.querySelectorAll('[data-tool="doc-tab"]').length`);
    await evalJs(`window.dispatchEvent(new CustomEvent('rustpdf:open-external-files', { detail: ['C:\\\\Temp\\\\ExplorerDoc3.pdf'] }))`);
    await sleep(260);
    const afterExt1 = await evalJs(`({
      count: document.querySelectorAll('[data-tool="doc-tab"]').length,
      activeTitle: document.querySelector('.doc-tab.active .doc-tab-title')?.textContent?.trim() || ''
    })`);
    assert(
      afterExt1.count === countBeforeExt + 1 && afterExt1.activeTitle.includes("ExplorerDoc3.pdf"),
      `Suite 27: External file did not append and activate new tab: ${JSON.stringify(afterExt1)}`
    );
    // Switch to Tab A first, then re-dispatch same external file -> must NOT duplicate, must switch back to ExplorerDoc3.pdf
    await evalJs(`document.querySelector('[data-tool="doc-tab"][data-doc-id="${tabAId}"]').click()`);
    await sleep(120);
    await evalJs(`window.dispatchEvent(new CustomEvent('rustpdf:open-external-files', { detail: ['C:\\\\Temp\\\\ExplorerDoc3.pdf'] }))`);
    await sleep(220);
    const afterExt2 = await evalJs(`({
      count: document.querySelectorAll('[data-tool="doc-tab"]').length,
      activeTitle: document.querySelector('.doc-tab.active .doc-tab-title')?.textContent?.trim() || ''
    })`);
    assert(
      afterExt2.count === afterExt1.count && afterExt2.activeTitle.includes("ExplorerDoc3.pdf"),
      `Suite 27: Duplicate external file opened extra tab or failed to switch: ${JSON.stringify(afterExt2)}`
    );

    // (c) Tab pointer drag-and-drop reorder inside .doc-tabs-bar
    await evalJs(`window.__E2E_CALLS__ = []`);
    const orderBefore = await evalJs(`Array.from(document.querySelectorAll('[data-tool="doc-tab"]')).map(el => el.getAttribute('data-doc-id'))`);
    const reorderCoords = await evalJs(`(() => {
      const tabs = document.querySelectorAll('[data-tool="doc-tab"]');
      const r0 = tabs[0].getBoundingClientRect();
      const r1 = tabs[1].getBoundingClientRect();
      return {
        x0: r0.left + r0.width / 2,
        y0: r0.top + r0.height / 2,
        x1: r1.right - 6,
        y1: r1.top + r1.height / 2
      };
    })()`);
    await mouseMove(reorderCoords.x0, reorderCoords.y0, 0);
    await mouseDown(reorderCoords.x0, reorderCoords.y0);
    await mouseMove(reorderCoords.x0 + 12, reorderCoords.y0, 1);
    await sleep(40);
    await mouseMove(reorderCoords.x1, reorderCoords.y1, 1);
    await sleep(60);
    await mouseUp(reorderCoords.x1, reorderCoords.y1);
    await sleep(160);
    const orderAfter = await evalJs(`Array.from(document.querySelectorAll('[data-tool="doc-tab"]')).map(el => el.getAttribute('data-doc-id'))`);
    const detachCalledDuringReorder = await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'detach_tab_to_new_window')`);
    assert(
      orderAfter.length === orderBefore.length &&
        orderAfter[0] !== orderBefore[0] &&
        !detachCalledDuringReorder,
      `Suite 27: Tab drag-reorder failed before=${JSON.stringify(orderBefore)} after=${JSON.stringify(orderAfter)} detachCalled=${detachCalledDuringReorder}`
    );

    // (d) Tab tear-off detach to new window
    await evalJs(`window.__E2E_CALLS__ = []`);
    const countBeforeDetach = orderAfter.length;
    const detachInfo = await evalJs(`(() => {
      const tabs = document.querySelectorAll('[data-tool="doc-tab"]');
      const target = tabs[tabs.length - 1];
      const r = target.getBoundingClientRect();
      const bar = document.querySelector('.doc-tabs-bar').getBoundingClientRect();
      return {
        docId: target.getAttribute('data-doc-id'),
        x: r.left + r.width / 2,
        y: r.top + r.height / 2,
        dropY: bar.bottom + 120
      };
    })()`);
    await mouseMove(detachInfo.x, detachInfo.y, 0);
    await mouseDown(detachInfo.x, detachInfo.y);
    await mouseMove(detachInfo.x, detachInfo.y + 16, 1);
    await sleep(40);
    await mouseMove(detachInfo.x, detachInfo.dropY, 1);
    await sleep(80);
    const ghostCheck = await evalJs(`(() => {
      const g = document.querySelector('[data-tool="tab-detach-ghost"]');
      return { visible: !!g, text: g?.innerText || '' };
    })()`);
    assert(
      ghostCheck.visible && !new RegExp(viRe).test(ghostCheck.text),
      `Suite 27: Tab detach ghost missing or has VI leak in EN mode: ${JSON.stringify(ghostCheck)}`
    );
    await mouseUp(detachInfo.x, detachInfo.dropY);
    await sleep(220);
    const detachCall = await evalJs(`window.__E2E_CALLS__.find(c => c.cmd === 'detach_tab_to_new_window') || null`);
    const countAfterDetach = await evalJs(`document.querySelectorAll('[data-tool="doc-tab"]').length`);
    assert(
      detachCall &&
        detachCall.args?.docId === detachInfo.docId &&
        typeof detachCall.args?.screenX === "number" &&
        typeof detachCall.args?.screenY === "number" &&
        countAfterDetach === countBeforeDetach - 1,
      `Suite 27: Tab tear-off detach failed call=${JSON.stringify(detachCall)} count=${countBeforeDetach}->${countAfterDetach}`
    );

    // (e) Left sidebar >= 280px, single-line .sidebar-tab heights <= 36px, and 0 VI leaks in EN mode on signature banner
    await evalJs(`document.querySelector('[data-tool="doc-tab"][data-doc-id="${tabAId}"]').click()`);
    await sleep(160);
    const sidebarAndBanner = await evalJs(`(() => {
      const sb = document.querySelector('.sidebar-left')?.getBoundingClientRect();
      const tabHeights = Array.from(document.querySelectorAll('.sidebar-tab')).map(b => b.getBoundingClientRect().height);
      const bannerText = document.querySelector('[data-tool="sig-banner"]')?.innerText || '';
      return { w: sb?.width || 0, tabHeights, bannerText };
    })()`);
    assert(
      sidebarAndBanner.w >= 280 &&
        sidebarAndBanner.tabHeights.length > 0 &&
        sidebarAndBanner.tabHeights.every((h) => h <= 36),
      `Suite 27: Left sidebar width < 280 or wrapped tabs: ${JSON.stringify(sidebarAndBanner)}`
    );
    assert(
      sidebarAndBanner.bannerText.length > 0 && !new RegExp(viRe).test(sidebarAndBanner.bannerText),
      `Suite 27: Signature banner missing or has VI leak in EN mode: ${JSON.stringify(sidebarAndBanner.bannerText)}`
    );

    assert(exceptions.length === 0, `Suite 27: Uncaught JS exceptions detected: ${JSON.stringify(exceptions)}`);
    console.log("SUITE 27 PASS: Per-Tab Search Isolation, External File Tab-Append, Drag-Reorder, Tear-Off Detach & 288px Sidebar");

    // =========================================================================
    // SUITE 28: Smart Search (All Tabs Scope, Fuzzy Suggestions, OCR Badge) & Cross-Window Tab Merge
    // =========================================================================
    // (a) Toggle search scope to All Open Tabs -> verify search_smart called with all open docIds & grouped results
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-tool="search-scope-toggle"]').click()`);
    await sleep(220);
    const allTabsSearchCheck = await evalJs(`(() => {
      const call = window.__E2E_CALLS__.find(c => c.cmd === 'search_smart');
      const groups = document.querySelectorAll('[data-tool="search-doc-group"]').length;
      const ocrBadge = document.querySelector('[data-tool="search-ocr-badge"]')?.innerText || '';
      return { docIdCount: call?.args?.docIds?.length || 0, groups, ocrBadge };
    })()`);
    assert(
      allTabsSearchCheck.docIdCount >= 2 && allTabsSearchCheck.groups >= 2 && allTabsSearchCheck.ocrBadge.length > 0,
      `Suite 28: All-tabs search or OCR badge failed: ${JSON.stringify(allTabsSearchCheck)}`
    );

    // Verify full-height search results list & collapsible per-tab accordion toggle
    const fullHeightAndCollapse = await evalJs(`(() => {
      const listEl = document.querySelector('.inspector-card.search-results-card .inspector-list');
      const maxH = listEl ? getComputedStyle(listEl).maxHeight : '';
      const beforeItems = document.querySelectorAll('[data-tool="search-match-item"]').length;
      document.querySelector('[data-tool="search-doc-group-toggle"]').click();
      return { maxH, beforeItems };
    })()`);
    await sleep(60);
    const afterCollapseItems = await evalJs(`document.querySelectorAll('[data-tool="search-match-item"]').length`);
    assert(
      fullHeightAndCollapse.maxH === "none" && afterCollapseItems < fullHeightAndCollapse.beforeItems,
      `Suite 28: Search full-height (${fullHeightAndCollapse.maxH}) or group collapse (${fullHeightAndCollapse.beforeItems} -> ${afterCollapseItems}) failed`
    );
    // Re-expand group 0
    await evalJs(`document.querySelector('[data-tool="search-doc-group-toggle"]').click()`);
    await sleep(60);

    // Clicking a match item from another tab switches to that tab
    const secondGroupDocId = await evalJs(`document.querySelectorAll('[data-tool="search-match-item"][data-doc-id]')[2]?.getAttribute('data-doc-id') || ''`);
    if (secondGroupDocId) {
      await evalJs(`document.querySelectorAll('[data-tool="search-match-item"][data-doc-id]')[2].click()`);
      await sleep(160);
      const activeAfterJump = await evalJs(`document.querySelector('.doc-tab.active')?.getAttribute('data-doc-id') || ''`);
      assert(activeAfterJump === secondGroupDocId, `Suite 28: Cross-tab match click did not switch tab (${activeAfterJump} vs ${secondGroupDocId})`);
    }

    // (b) Fuzzy typo query -> 0 direct highlights, clickable suggestion chip triggers exact search!
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`(() => {
      const inp = document.querySelector('.qat-search input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(inp, 'thanh taon');
      inp.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(60);
    await evalJs(`document.querySelector('.qat-search-btn').click()`);
    await sleep(220);
    const fuzzyCheck = await evalJs(`(() => {
      const hls = document.querySelectorAll('.search-hl').length;
      const chips = Array.from(document.querySelectorAll('[data-tool="search-suggestion-chip"]')).map(el => el.innerText.trim());
      return { hls, chips };
    })()`);
    assert(
      fuzzyCheck.hls === 0 && fuzzyCheck.chips.some(c => c.includes("thanh toán")),
      `Suite 28: Fuzzy suggestion check failed: ${JSON.stringify(fuzzyCheck)}`
    );
    // Click the suggestion chip -> runs exact search and highlights matches
    await evalJs(`document.querySelector('[data-tool="search-suggestion-chip"]').click()`);
    await sleep(220);
    assert(
      (await evalJs(`document.querySelectorAll('.search-hl').length`)) > 0,
      "Suite 28: Clicking fuzzy suggestion chip did not execute search and highlight matches"
    );
    // Switch scope back to Current
    await evalJs(`document.querySelector('[data-tool="search-scope-toggle"]').click()`);
    await sleep(140);

    // (c) Dock preview banner on receiving window + importing transferred tabs
    await evalJs(`window.dispatchEvent(new CustomEvent('rustpdf:dock-preview', { detail: { active: true, tabCount: 2 } }))`);
    await sleep(80);
    const dockBannerText = await evalJs(`document.querySelector('[data-tool="dock-drop-banner"]')?.innerText || ''`);
    assert(
      dockBannerText.length > 0 && !new RegExp(viRe).test(dockBannerText),
      `Suite 28: Dock preview banner missing or VI leak in EN mode: "${dockBannerText}"`
    );
    await evalJs(`window.dispatchEvent(new CustomEvent('rustpdf:dock-preview', { detail: { active: false, tabCount: 0 } }))`);
    await sleep(60);

    const tabsBeforeImport = await evalJs(`document.querySelectorAll('[data-tool="doc-tab"]').length`);
    await evalJs(`window.dispatchEvent(new CustomEvent('rustpdf:import-transferred-tabs', {
      detail: [{
        doc: { doc_id: 'imp-doc-1', file_path: 'C:\\\\Temp\\\\MergedFromPeer.pdf', file_name: 'MergedFromPeer.pdf', page_count: 5, pages: Array.from({length:5}, (_,i)=>({index:i,width_pt:595.28,height_pt:841.89,rotation:0})), dirty: false, can_undo: false, can_redo: false, revision: 1 },
        current_page: 2,
        zoom: 1.25
      }]
    }))`);
    await sleep(200);
    const afterImport = await evalJs(`({
      count: document.querySelectorAll('[data-tool="doc-tab"]').length,
      activeName: document.querySelector('.doc-tab.active .doc-tab-title')?.textContent?.trim() || ''
    })`);
    assert(
      afterImport.count === tabsBeforeImport + 1 && afterImport.activeName.includes("MergedFromPeer.pdf"),
      `Suite 28: Importing transferred tab failed: ${JSON.stringify(afterImport)}`
    );

    // (d) Whole-window drag merge-all request -> sends all open tabs in order & calls force_exit_app
    await evalJs(`window.__E2E_CALLS__ = []`);
    const openCountBeforeMergeAll = afterImport.count;
    await evalJs(`window.dispatchEvent(new CustomEvent('rustpdf:window-merge-all-request', { detail: { targetPipe: '\\\\\\\\.\\\\pipe\\\\RustPDF_Win_99999' } }))`);
    await sleep(220);
    const mergeAllCheck = await evalJs(`(() => {
      const tr = window.__E2E_CALLS__.find(c => c.cmd === 'transfer_tabs_to_peer_window');
      const exited = window.__E2E_CALLS__.some(c => c.cmd === 'force_exit_app');
      return { transferredCount: tr?.args?.tabs?.length || 0, targetPipe: tr?.args?.targetPipe || '', exited };
    })()`);
    assert(
      mergeAllCheck.transferredCount === openCountBeforeMergeAll &&
        mergeAllCheck.targetPipe.includes("RustPDF_Win_99999") &&
        mergeAllCheck.exited,
      `Suite 28: Whole-window merge-all failed: ${JSON.stringify(mergeAllCheck)}`
    );

    // (e) Single-tab window drag-to-merge into peer window (tabs.length === 1!)
    await evalJs(`document.querySelector('[data-tool="qat-new"]').click()`);
    await sleep(250);
    assert((await evalJs(`document.querySelectorAll('[data-tool="doc-tab"]').length`)) === 1, "Suite 28: Expected 1 tab for single-tab drag test");
    await evalJs(`window.__E2E_CALLS__ = []; window.__MOCK_PEER_TARGET__ = { pid: 88888, pipe_name: '\\\\\\\\.\\\\pipe\\\\RustPDF_Win_88888' };`);
    const singleTabCoords = await evalJs(`(() => {
      const tab = document.querySelector('[data-tool="doc-tab"]');
      const r = tab.getBoundingClientRect();
      const bar = document.querySelector('.doc-tabs-bar').getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2, dropY: bar.bottom + 120 };
    })()`);
    await mouseMove(singleTabCoords.x, singleTabCoords.y, 0);
    await mouseDown(singleTabCoords.x, singleTabCoords.y);
    await mouseMove(singleTabCoords.x, singleTabCoords.y + 16, 1);
    await sleep(40);
    await mouseMove(singleTabCoords.x, singleTabCoords.dropY, 1);
    await sleep(120);
    const singleMergeGhost = await evalJs(`!!document.querySelector('[data-tool="tab-detach-ghost"].merge-mode')`);
    assert(singleMergeGhost, "Suite 28: Single-tab drag over peer window did not show merge-mode ghost");
    await mouseUp(singleTabCoords.x, singleTabCoords.dropY);
    await sleep(240);
    const singleMergeDone = await evalJs(`({
      transferred: window.__E2E_CALLS__.some(c => c.cmd === 'transfer_tabs_to_peer_window'),
      exited: window.__E2E_CALLS__.some(c => c.cmd === 'force_exit_app')
    })`);
    await evalJs(`window.__MOCK_PEER_TARGET__ = null`);
    assert(
      singleMergeDone.transferred && singleMergeDone.exited,
      `Suite 28: Single-tab drag-to-merge failed: ${JSON.stringify(singleMergeDone)}`
    );

    assert(exceptions.length === 0, `Suite 28: Uncaught JS exceptions detected: ${JSON.stringify(exceptions)}`);
    console.log("SUITE 28 PASS: Smart Search (All Tabs, Fuzzy Suggestions, OCR Badge) & Cross-Window Tab/Window Merge");

    // =========================================================================
    // SUITE 29: Rulers, Viewport Grid, Unit Switch, Guide Lines & Snap-to-Grid
    // =========================================================================
    await evalJs(`document.querySelector('[data-tool="qat-new"]').click()`); // Open fresh blank PDF after Suite 28 merged last tab
    await sleep(220);
    await evalJs(`document.querySelector('[data-ribbon-tab="home"]').click()`); // Home tab
    await sleep(80);
    await keyPress("r", "KeyR", 2 /* Ctrl */);
    await sleep(120);
    const rulerInit = await evalJs(`(() => {
      const shell = document.querySelector('.canvas-ruler-shell');
      const rh = document.querySelector('[data-tool="ruler-h"]')?.getBoundingClientRect();
      const rv = document.querySelector('[data-tool="ruler-v"]')?.getBoundingClientRect();
      const unit = document.querySelector('[data-tool="ruler-unit-btn"]')?.textContent?.trim();
      return {
        rulersAttr: shell?.getAttribute('data-rulers'),
        hw: rh?.width || 0,
        hh: rh?.height || 0,
        vw: rv?.width || 0,
        vh: rv?.height || 0,
        unit,
      };
    })()`);
    assert(
      rulerInit.rulersAttr === "on" && rulerInit.hw > 200 && rulerInit.hh >= 20 && rulerInit.vh > 200 && rulerInit.unit === "mm",
      `Suite 29: Rulers failed to activate: ${JSON.stringify(rulerInit)}`
    );

    const expectedUnits = ["cm", "in", "pt", "mm"];
    for (const expU of expectedUnits) {
      await evalJs(`document.querySelector('[data-tool="ruler-unit-btn"]').click()`);
      await sleep(50);
      const curU = await evalJs(`document.querySelector('[data-tool="ruler-unit-btn"]')?.textContent?.trim()`);
      assert(curU === expU, `Suite 29: Expected ruler unit '${expU}', got '${curU}'`);
    }

    // Enable Grid independently via Ctrl+U, verify it stays ON even when Rulers toggle OFF
    await keyPress("u", "KeyU", 2 /* Ctrl */);
    await sleep(120);
    const gridOnCheck = await evalJs(`(() => {
      const g = document.querySelector('[data-tool="viewport-grid"]')?.getBoundingClientRect();
      const shell = document.querySelector('.canvas-ruler-shell');
      return { attr: shell?.getAttribute('data-grid'), w: g?.width || 0, h: g?.height || 0 };
    })()`);
    assert(gridOnCheck.attr === "on" && gridOnCheck.w > 200 && gridOnCheck.h > 200, `Suite 29: Viewport grid failed: ${JSON.stringify(gridOnCheck)}`);

    await keyPress("r", "KeyR", 2 /* Ctrl */); // Rulers OFF, Grid stays ON
    await sleep(100);
    const gridIndependent = await evalJs(`({
      rulers: document.querySelector('.canvas-ruler-shell')?.getAttribute('data-rulers'),
      grid: document.querySelector('.canvas-ruler-shell')?.getAttribute('data-grid'),
      hasGridCanvas: !!document.querySelector('[data-tool="viewport-grid"]'),
    })`);
    assert(gridIndependent.rulers === "off" && gridIndependent.grid === "on" && gridIndependent.hasGridCanvas, `Suite 29: Grid should stay ON independently: ${JSON.stringify(gridIndependent)}`);

    await keyPress("r", "KeyR", 2 /* Ctrl */); // Turn Rulers back ON
    await sleep(120);

    // Drag vertical guide from left ruler (to ~65% page width) and horizontal guide from top ruler (to ~45% page height)
    const dragPts = await evalJs(`(() => {
      const rv = document.querySelector('[data-tool="ruler-v"]').getBoundingClientRect();
      const rh = document.querySelector('[data-tool="ruler-h"]').getBoundingClientRect();
      const st = document.querySelector('.page-stage').getBoundingClientRect();
      return {
        vx: rv.left + rv.width / 2,
        vy: rv.top + rv.height * 0.4,
        vDropX: st.left + st.width * 0.65,
        hx: rh.left + rh.width * 0.4,
        hy: rh.top + rh.height / 2,
        hDropY: st.top + st.height * 0.45,
      };
    })()`);
    await mouseMove(dragPts.vx, dragPts.vy, 0);
    await mouseDown(dragPts.vx, dragPts.vy);
    await sleep(30);
    await mouseMove(dragPts.vDropX, dragPts.vy, 1);
    await mouseUp(dragPts.vDropX, dragPts.vy);
    await sleep(100);

    await mouseMove(dragPts.hx, dragPts.hy, 0);
    await mouseDown(dragPts.hx, dragPts.hy);
    await sleep(30);
    await mouseMove(dragPts.hx, dragPts.hDropY, 1);
    await mouseUp(dragPts.hx, dragPts.hDropY);
    await sleep(100);
    const guideCounts = await evalJs(`({
      v: document.querySelectorAll('.user-guide.axis-v').length,
      h: document.querySelectorAll('.user-guide.axis-h').length,
    })`);
    assert(
      guideCounts.v === 1 && guideCounts.h === 1,
      `Suite 29: Dragging guides from rulers failed: ${JSON.stringify(guideCounts)}`
    );

    // Edit tab -> Insert Rect -> Enable Snap Grid -> Drag rect near vertical guide -> Snap triggers & commits
    await evalJs(`document.querySelector('[data-ribbon-tab="edit"]').click()`);
    await sleep(80);
    await evalJs(`document.querySelector('[data-tool="insert-rect"]').click()`);
    await sleep(180);
    await evalJs(`document.querySelector('[data-tool="edit-toggle-snap-grid"]').click()`);
    await sleep(80);
    assert(await evalJs(`document.querySelector('[data-tool="edit-toggle-snap-grid"]').classList.contains('active') && !!document.querySelector('[data-tool="status-snap-grid"].active')`), "Suite 29: Snap Grid toggle failed");

    const snapDragInfo = await evalJs(`(() => {
      const sr = document.querySelector('.page-stage').getBoundingClientRect();
      const br = document.querySelector('.obj-box.type-path.selected').getBoundingClientRect();
      const vg = document.querySelector('.user-guide.axis-v');
      const vNorm = parseFloat(vg.style.left) / 100;
      const guideX = sr.left + vNorm * sr.width;
      return {
        ox: br.left + br.width / 2,
        oy: br.top + br.height / 2,
        brLeft: br.left,
        guideX,
        deltaX: (guideX - br.left) + 2,
      };
    })()`);
    await mouseMove(snapDragInfo.ox, snapDragInfo.oy, 0);
    await mouseDown(snapDragInfo.ox, snapDragInfo.oy);
    await mouseMove(snapDragInfo.ox + snapDragInfo.deltaX, snapDragInfo.oy, 1);
    await sleep(60);
    assert(await evalJs(`!!document.querySelector('.user-guide.axis-v.is-snapped')`), "Suite 29: Vertical guide did not highlight on snap");
    await mouseUp(snapDragInfo.ox + snapDragInfo.deltaX, snapDragInfo.oy);
    await sleep(220);
    const snappedRectLeft = await evalJs(`document.querySelector('.obj-box.type-path.selected').getBoundingClientRect().left`);
    assert(
      Math.abs(snappedRectLeft - snapDragInfo.guideX) <= 3,
      `Suite 29: Rect left did not snap to guide: got=${snappedRectLeft} expected=${snapDragInfo.guideX}`
    );

    // Zero VI leaks in EN mode with Rulers/Grid/Snap visible
    assert(!(await evalJs(`new RegExp("${viRe}").test(document.body.innerText)`)), "Suite 29: VI leak detected in EN Rulers/Grid UI");

    // Double-click horizontal guide to remove one, then right-click corner unit button to clear remaining guides
    await evalJs(`document.querySelector('.user-guide.axis-h').dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))`);
    await sleep(80);
    assert((await evalJs(`document.querySelectorAll('.user-guide').length`)) === 1, "Suite 29: Double-click did not remove guide");
    await evalJs(`document.querySelector('[data-tool="ruler-unit-btn"]').dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }))`);
    await sleep(80);
    assert((await evalJs(`document.querySelectorAll('.user-guide').length`)) === 0, "Suite 29: Right-click corner did not clear guides");

    // Cleanly toggle OFF Rulers, Grid & Snap
    await evalJs(`document.querySelector('[data-tool="edit-toggle-snap-grid"]').click()`);
    await evalJs(`document.querySelector('[data-tool="status-grid"]').click()`);
    await evalJs(`document.querySelector('[data-tool="status-rulers"]').click()`);
    await sleep(80);
    assert(
      await evalJs(`document.querySelector('.canvas-ruler-shell')?.getAttribute('data-rulers') === 'off' && document.querySelector('.canvas-ruler-shell')?.getAttribute('data-grid') === 'off'`),
      "Suite 29: Failed to toggle off rulers & grid"
    );

    assert(exceptions.length === 0, `Suite 29: Uncaught JS exceptions detected: ${JSON.stringify(exceptions)}`);
    console.log("SUITE 29 PASS: Rulers, Viewport Grid, Unit Switch, Draggable Guides & Snap-to-Grid/Guides");

    // =========================================================================
    // SUITE 30: Extended Shapes, Rotation Sign, Z-Step, Shift Off-Page Resize, Batch Move/Align/Duplicate/Delete & Masked Paragraph Edit
    // =========================================================================
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-ribbon-tab="edit"]').click()`); // Edit tab
    await sleep(80);
    await keyPress("Escape", "Escape");
    await sleep(60);

    // 1. Insert ellipse shape -> rotate +90 deg CW -> Inspector rotation shows "90.0"
    await evalJs(`document.querySelector('[data-tool="insert-ellipse"]').click()`);
    await sleep(180);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'insert_shape_object')`), "Suite 30: insert_shape_object not called for ellipse");

    await evalJs(`document.querySelector('[data-tool="inspector-rotate-cw"]').click()`);
    await sleep(180);
    const rotInputVal = await evalJs(`document.querySelector('[data-tool="inspector-rot-input"]')?.value`);
    assert(Math.abs(Number(rotInputVal) - 90) < 0.2, `Suite 30: Expected CW rotation input 90.0, got '${rotInputVal}'`);

    // 2. Extended style (dashed stroke) -> set_object_style_ext
    await evalJs(`(() => {
      const sel = document.querySelector('[data-tool="inspector-dash-select"]');
      const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set;
      setter.call(sel, 'dashed');
      sel.dispatchEvent(new Event('change', { bubbles: true }));
    })()`);
    await sleep(140);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'set_object_style_ext' && Array.isArray(c.args.req?.dash_pattern) && c.args.req.dash_pattern.length === 2)`),
      "Suite 30: set_object_style_ext dashed pattern not called"
    );

    // 3. Z-step backward & forward preserve selection cleanly
    await evalJs(`document.querySelector('[data-tool="inspector-z-backward"]').click()`);
    await sleep(160);
    await evalJs(`document.querySelector('[data-tool="inspector-z-forward"]').click()`);
    await sleep(160);
    assert(
      await evalJs(`
        window.__E2E_CALLS__.some(c => c.cmd === 'reorder_object_z_step' && c.args.mode === 'backward') &&
        window.__E2E_CALLS__.some(c => c.cmd === 'reorder_object_z_step' && c.args.mode === 'forward') &&
        document.querySelectorAll('.obj-box.selected').length === 1
      `),
      "Suite 30: Z-step forward/backward or selection continuity failed"
    );

    // 4. Shift + corner NW resize past left/top page edge -> off-page preserved + aspect locked
    const shiftPre = await evalJs(`(() => {
      const sr = document.querySelector('.page-stage').getBoundingClientRect();
      const br = document.querySelector('.obj-box.selected').getBoundingClientRect();
      const nw = document.querySelector('.obj-box.selected .obj-handle.nw').getBoundingClientRect();
      return {
        stageLeft: sr.left,
        stageTop: sr.top,
        ratio: br.width / Math.max(1, br.height),
        hx: nw.left + nw.width / 2,
        hy: nw.top + nw.height / 2,
      };
    })()`);
    await mouseMove(shiftPre.hx, shiftPre.hy, 0, 8);
    await mouseDown(shiftPre.hx, shiftPre.hy, "left", 1, 1, 8);
    await mouseMove(shiftPre.stageLeft - 36, shiftPre.hy - 60, 1, 8);
    await mouseUp(shiftPre.stageLeft - 36, shiftPre.hy - 60, "left", 0, 1, 8);
    await sleep(240);
    const shiftPost = await evalJs(`(() => {
      const sr = document.querySelector('.page-stage').getBoundingClientRect();
      const br = document.querySelector('.obj-box.selected').getBoundingClientRect();
      return {
        stageLeft: sr.left,
        boxLeft: br.left,
        ratio: br.width / Math.max(1, br.height),
      };
    })()`);
    assert(
      shiftPost.boxLeft < shiftPost.stageLeft - 8 &&
        Math.abs(shiftPost.ratio - shiftPre.ratio) <= 0.06,
      `Suite 30: Shift off-page aspect-locked resize failed: ${JSON.stringify({ shiftPre, shiftPost })}`
    );

    // 5. Insert line -> Shift+click off-page ellipse -> multi-select group drag (+45px, NO double-addition!)
    await evalJs(`document.querySelector('[data-tool="insert-line"]').click()`);
    await sleep(180);
    const ellipsePick = await evalJs(`(() => {
      const others = Array.from(document.querySelectorAll('.obj-box:not(.type-text):not(.selected)'));
      others.sort((a, b) => a.getBoundingClientRect().left - b.getBoundingClientRect().left);
      const target = others[0];
      const r = target.getBoundingClientRect();
      return { x: r.left + 14, y: r.top + 14 };
    })()`);
    await mouseMove(ellipsePick.x, ellipsePick.y, 0, 8);
    await mouseDown(ellipsePick.x, ellipsePick.y, "left", 1, 1, 8);
    await mouseUp(ellipsePick.x, ellipsePick.y, "left", 0, 1, 8);
    await sleep(120);
    assert(
      await evalJs(`document.querySelectorAll('.obj-box.selected').length === 2 && !!document.querySelector('.obj-group-box')`),
      "Suite 30: Shift+click multi-select failed"
    );

    const beforeGroupDrag = await evalJs(`(() => {
      const g = document.querySelector('.obj-group-box').getBoundingClientRect();
      const boxes = Array.from(document.querySelectorAll('.obj-box.selected'));
      const lineBox = boxes[boxes.length - 1].getBoundingClientRect();
      return { groupLeft: g.left, ox: lineBox.right - 14, oy: lineBox.top + lineBox.height / 2 };
    })()`);
    await evalJs(`window.__E2E_CALLS__ = []`);
    await mouseMove(beforeGroupDrag.ox, beforeGroupDrag.oy, 0, 1);
    await mouseDown(beforeGroupDrag.ox, beforeGroupDrag.oy, "left", 1, 1, 1);
    await mouseMove(beforeGroupDrag.ox + 45, beforeGroupDrag.oy, 1, 1);
    await mouseUp(beforeGroupDrag.ox + 45, beforeGroupDrag.oy, "left", 0, 1, 1);
    await sleep(240);
    const afterGroupLeft = await evalJs(`document.querySelector('.obj-group-box')?.getBoundingClientRect().left`);
    assert(
      (await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'transform_objects_batch')`)) &&
        Math.abs((afterGroupLeft - beforeGroupDrag.groupLeft) - 45) <= 4,
      `Suite 30: Multi-select group move jumped/failed: delta=${afterGroupLeft - beforeGroupDrag.groupLeft}px`
    );

    // 6. Align Left -> Duplicate (Ctrl+D) -> Batch Delete (Delete)
    await evalJs(`document.querySelector('[data-tool="inspector-align-left"]').click()`);
    await sleep(150);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'align_objects' && c.args.op === 'left')`), "Suite 30: align_objects(left) not called");

    await keyPress("d", "KeyD", 2 /* Ctrl */);
    await sleep(160);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'duplicate_objects')`), "Suite 30: duplicate_objects not called on Ctrl+D");

    await keyPress("Delete", "Delete");
    await sleep(160);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'delete_objects_batch')`), "Suite 30: delete_objects_batch not called on Delete");

    // 7. Inline WYSIWYG paragraph edit -> render_page_masked + 8 handles + 4-edge move + wrap resize + split_text_block
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-tool="edit-paragraph"]').click()`);
    await sleep(160);
    await evalJs(`document.querySelector('.para-box').click()`);
    await sleep(200);
    assert(
      await evalJs(`
        window.__E2E_CALLS__.some(c => c.cmd === 'render_page_masked') &&
        !!document.querySelector('.inline-on-page-editor') &&
        document.querySelectorAll('.inline-resize-handle').length === 8 &&
        document.querySelectorAll('.inline-move-edge').length === 4
      `),
      "Suite 30: render_page_masked, 8 inline handles, or 4 inline move edges missing"
    );

    // Drag east handle narrower (-60px) and drag top move border (+30px, +25px), then Apply
    const eHandle = await evalJs(`(() => { const r = document.querySelector('[data-inline-handle="e"]').getBoundingClientRect(); return { x: r.left + r.width/2, y: r.top + r.height/2 }; })()`);
    await mouseMove(eHandle.x, eHandle.y, 0);
    await mouseDown(eHandle.x, eHandle.y);
    await mouseMove(eHandle.x - 60, eHandle.y, 1);
    await mouseUp(eHandle.x - 60, eHandle.y);
    await sleep(60);

    const topEdge = await evalJs(`(() => { const r = document.querySelector('[data-tool="inline-move-edge-top"]').getBoundingClientRect(); return { x: r.left + Math.max(10, r.width * 0.22), y: r.top + r.height/2 }; })()`);
    await mouseMove(topEdge.x, topEdge.y, 0);
    await mouseDown(topEdge.x, topEdge.y);
    await mouseMove(topEdge.x + 30, topEdge.y + 25, 1);
    await mouseUp(topEdge.x + 30, topEdge.y + 25);
    await sleep(60);

    await evalJs(`document.querySelector('.inline-on-page-editor .primary-btn').click()`);
    await sleep(180);
    const paraMoveCall = await evalJs(`window.__E2E_CALLS__.find(c => c.cmd === 'replace_paragraph_text')?.args?.req ?? null`);
    assert(
      paraMoveCall &&
        paraMoveCall.column_width_pt < 270 &&
        paraMoveCall.orig_norm_rect?.x > 0.14 &&
        paraMoveCall.orig_norm_rect?.y > 0.16 &&
        Array.isArray(paraMoveCall.first_baseline_norm) &&
        paraMoveCall.first_baseline_norm[1] > 0.175,
      `Suite 30: Inline wrap resize / edge move payload mismatch: ${JSON.stringify(paraMoveCall)}`
    );

    // Edit Text single-obj wrap width change routes to replace_paragraph_text (not replace_text_object)
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-tool="edit-text"]').click()`);
    let hasEditTextBox = false;
    for (let i = 0; i < 30; i++) {
      if (await evalJs(`!!document.querySelector('.obj-box.mode-edit-text')`)) {
        hasEditTextBox = true;
        break;
      }
      await sleep(50);
    }
    assert(hasEditTextBox, "Suite 30: .obj-box.mode-edit-text did not appear in Edit Text mode");
    await evalJs(`document.querySelector('.obj-box.mode-edit-text').click()`);
    let hasSingleHandleE = false;
    for (let i = 0; i < 30; i++) {
      if (await evalJs(`!!document.querySelector('[data-inline-handle="e"]')`)) {
        hasSingleHandleE = true;
        break;
      }
      await sleep(50);
    }
    if (!hasSingleHandleE) {
      const diagState = await evalJs(`({
        activeEditText: !!document.querySelector('[data-tool="edit-text"].active'),
        editTextBoxes: document.querySelectorAll('.obj-box.mode-edit-text').length,
        inlineCount: document.querySelectorAll('.inline-on-page-editor').length,
        handleCount: document.querySelectorAll('[data-inline-handle]').length,
        calls: (window.__E2E_CALLS__ || []).map(c => c.cmd),
      })`);
      assert(false, `Suite 30: [data-inline-handle="e"] missing after click: ${JSON.stringify(diagState)}`);
    }
    const eHandleSingle = await evalJs(`(() => { const r = document.querySelector('[data-inline-handle="e"]').getBoundingClientRect(); return { x: r.left + r.width/2, y: r.top + r.height/2 }; })()`);
    await mouseMove(eHandleSingle.x, eHandleSingle.y, 0);
    await mouseDown(eHandleSingle.x, eHandleSingle.y);
    await mouseMove(eHandleSingle.x - 45, eHandleSingle.y, 1);
    await mouseUp(eHandleSingle.x - 45, eHandleSingle.y);
    await sleep(60);
    await evalJs(`document.querySelector('.inline-on-page-editor .primary-btn').click()`);
    await sleep(160);
    assert(
      await evalJs(`
        window.__E2E_CALLS__.some(c => c.cmd === 'replace_paragraph_text' && c.args.req.column_width_pt < 270) &&
        !window.__E2E_CALLS__.some(c => c.cmd === 'replace_text_object')
      `),
      "Suite 30: Narrowing single text object width in Edit Text should route to replace_paragraph_text"
    );

    // Reopen paragraph for split_text_block verification
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-tool="edit-paragraph"]').click()`);
    await sleep(150);
    await evalJs(`document.querySelector('.para-box').click()`);
    await sleep(180);
    await evalJs(`(() => {
      const ta = document.querySelector('.inline-rich-textarea');
      ta.focus();
      ta.setSelectionRange(12, 12);
    })()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="split-textbox-btn"]').click()`);
    await sleep(180);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'split_text_block' && c.args.charsBefore === 11)`),
      "Suite 30: split_text_block not called with the characters before the caret"
    );

    // 8. Letterhead block: cut line between its lines, no wrapping while typing, nothing sent when nothing changed
    const s30Wait = async (cond, ms) => {
      for (const end = Date.now() + ms; Date.now() < end; await sleep(50)) if (await evalJs(cond)) return;
      assert(false, `Suite 30: timed out waiting for ${cond}`);
    };
    await evalJs(`window.__E2E_LETTERHEAD__ = true`);
    await evalJs(`document.querySelector('[data-tool="view-mode"], [data-tool="mode-view"], [data-tool="hand-tool"]')?.click()`);
    await sleep(120);
    await evalJs(`document.querySelector('[data-tool="edit-text"]').click()`);
    await s30Wait(`!!document.querySelector('[data-tool="cut-text-block"]')`, 3000);
    const cut = await evalJs(`(() => {
      const cuts = document.querySelectorAll('[data-tool="cut-text-block"]');
      const b = cuts[0].getBoundingClientRect();
      const box = cuts[0].parentElement.getBoundingClientRect();
      return { n: cuts.length, x: b.left + b.width / 2, y: b.top + b.height / 2, rel: (b.top + b.height / 2 - box.top) / box.height, tip: cuts[0].title };
    })()`);
    assert(cut.n === 1 && cut.rel > 0.4 && cut.rel < 0.7 && cut.tip === "Split here", `Suite 30: cut line misplaced: ${JSON.stringify(cut)}`);

    await evalJs(`window.__E2E_CALLS__ = []; document.querySelector('.obj-box.mode-edit-text').click()`);
    await s30Wait(`!!document.querySelector('.inline-rich-textarea')`, 2000);
    const stage = () => evalJs(`(() => {
      const box = document.querySelector('.inline-on-page-editor').getBoundingClientRect();
      const ta = document.querySelector('.inline-rich-textarea');
      const mirror = document.querySelector('.inline-rich-mirror').getBoundingClientRect();
      const range = document.createRange();
      range.selectNodeContents(document.querySelector('.inline-rich-mirror'));
      return { text: range.getBoundingClientRect().width, noWrap: !!document.querySelector('.inline-text-stage.no-wrap'), w: box.width, h: mirror.height, cx: box.left + box.width / 2, overflow: ta.scrollWidth - ta.clientWidth };
    })()`);
    const st0 = await stage();
    await evalJs(`document.querySelector('.inline-on-page-editor .primary-btn').click()`);
    await sleep(150);
    assert(
      await evalJs(`!document.querySelector('.inline-on-page-editor') && !window.__E2E_CALLS__.some(c => /replace_|split_/.test(c.cmd))`),
      "Suite 30: applying an untouched block must close the editor without rewriting the page"
    );
    await evalJs(`document.querySelector('.obj-box.mode-edit-text').click()`);
    await s30Wait(`!!document.querySelector('.inline-rich-textarea')`, 2000);
    await evalJs(`(() => {
      const ta = document.querySelector('.inline-rich-textarea');
      const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set;
      set.call(ta, ta.value + " AND A MUCH LONGER LINE THAN BEFORE");
      ta.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    await sleep(120);
    const st1 = await stage();
    assert(
      st0.noWrap && Math.abs(st1.h - st0.h) < 1 && st1.w > st0.w + 40 && Math.abs(st1.cx - st0.cx) < 1.5 && st1.overflow <= 1,
      `Suite 30: a lone line must grow without wrapping, around its centre: ${JSON.stringify([st0, st1])}`
    );
    assert(st1.w - st1.text < 12, `Suite 30: the editor box must be as wide as its text: ${JSON.stringify(st1)}`);
    await evalJs(`document.querySelector('.inline-on-page-editor .primary-btn').click()`);
    await sleep(150);
    assert(
      await evalJs(`(() => { const r = window.__E2E_CALLS__.find(c => c.cmd === 'replace_paragraph_text')?.args?.req; return !!r && r.keep_lines === true && r.wrap === false && r.align === "center"; })()`),
      "Suite 30: edited letterhead must be written line by line without wrapping"
    );
    await s30Wait(`!!document.querySelector('[data-tool="cut-text-block"]')`, 3000);
    await evalJs(`window.__E2E_CALLS__ = []; document.querySelector('[data-tool="cut-text-block"]').click()`);
    await sleep(150);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'split_text_block' && c.args.charsBefore === 10) && !document.querySelector('.inline-on-page-editor')`),
      "Suite 30: clicking the cut line must split after the first line without opening the editor"
    );
    // Split Text mode: one button, horizontal cuts between lines and vertical cuts between characters
    await evalJs(`document.querySelector('[data-tool="split-text"]').click()`);
    await s30Wait(`!!document.querySelector('[data-tool="text-cut-block"]')`, 3000);
    await sleep(150);
    const cutBox = await evalJs(`(() => { const r = document.querySelector('[data-tool="text-cut-block"]').getBoundingClientRect(); return { x: r.left, y: r.top, w: r.width, h: r.height }; })()`);
    const guideAt = async (fx, fy) => {
      await mouseMove(cutBox.x + cutBox.w * fx, cutBox.y + cutBox.h * fy, 0);
      await sleep(80);
      return evalJs(`(() => {
        const g = document.querySelector('[data-tool="text-cut-guide"]');
        if (!g) return null;
        const r = g.getBoundingClientRect();
        return { kind: g.classList.contains('line') ? 'line' : 'word', n: Number(g.dataset.charsBefore), x: r.left, y: r.top, w: r.width, h: r.height };
      })()`);
    };
    const between = await guideAt(0.7, 0.5);
    assert(between?.kind === "line" && between.n === 10 && between.w > cutBox.w * 0.95, `Suite 30: cut between lines: ${JSON.stringify(between)}`);
    // The blank after "CỤC" sits at 0.17..0.18 of the page, (0.175 - 0.14) / 0.3 of the block
    const word = await guideAt(0.13, 0.8);
    assert(
      word?.kind === "word" && word.n === 13 && Math.abs(word.x - (cutBox.x + (cutBox.w * 0.035) / 0.3)) < 3 && word.h > cutBox.h * 0.4,
      `Suite 30: cut between words must sit in the real gap: ${JSON.stringify([word, cutBox])}`
    );
    await evalJs(`window.__E2E_CALLS__ = []`);
    await mouseDown(cutBox.x + cutBox.w * 0.13, cutBox.y + cutBox.h * 0.8);
    await mouseUp(cutBox.x + cutBox.w * 0.13, cutBox.y + cutBox.h * 0.8);
    await sleep(200);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'split_text_block' && c.args.charsBefore === 13) && document.querySelector('[data-tool="split-text"]').classList.contains('active') && !document.querySelector('.inline-on-page-editor')`),
      "Suite 30: clicking must split at the shown cut and keep Split Text on for the next one"
    );
    await evalJs(`document.querySelector('[data-tool="split-text"]').click()`);
    await sleep(80);
    assert(await evalJs(`!document.querySelector('[data-tool="text-cut-block"]')`), "Suite 30: Split Text did not turn off");
    await evalJs(`window.__E2E_LETTERHEAD__ = false`);

    assert(!(await evalJs(`new RegExp("${viRe}").test(document.body.innerText)`)), "Suite 30: VI leak detected in EN mode");
    assert(exceptions.length === 0, `Suite 30: Uncaught JS exceptions detected: ${JSON.stringify(exceptions)}`);
    console.log("SUITE 30 PASS: Extended Shapes, Rotation Sign, Z-Step, Shift Off-Page Resize, Batch Ops & Masked Paragraph Split");

    // =========================================================================
    // SUITE 31: Automatic Updates (status pill, confirm, blocked installs, manual check, on/off switch)
    // =========================================================================
    const updPill = `document.querySelector('[data-tool="update-pill"]')`;
    const updConfirm = `document.querySelector('[data-tool="update-confirm"]')`;
    const installCalls = `window.__E2E_CALLS__.filter(c => c.cmd === 'install_update').length`;
    assert(!(await evalJs(`!!${updPill}`)), "Suite 31: update pill must stay hidden while up to date");

    await evalJs(`window.__E2E_CALLS__ = []`);
    await emitUpdate({ state: "ready", new_version: "9.8.7" });
    await sleep(120);
    assert((await evalJs(`${updPill}?.innerText || ""`)).includes("9.8.7"), "Suite 31: pill must name the new version");
    await evalJs(`${updPill}.click()`);
    await sleep(100);
    assert(await evalJs(`!!${updConfirm}`), "Suite 31: clicking the pill must ask before installing");
    assert((await evalJs(installCalls)) === 0, "Suite 31: nothing may be installed before confirmation");
    await evalJs(`document.querySelector('[data-tool="update-later"]').click()`);
    await sleep(100);
    assert(!(await evalJs(`!!${updConfirm}`)) && (await evalJs(`!!${updPill}`)), "Suite 31: Later must close the dialog and keep the pill");

    // The backend refuses while work is unsaved: the reason is shown and the app stays usable
    for (const [code, words] of [["unsaved", "unsaved"], ["other_windows", "other RustPDF windows"], ["cancelled", "cancelled"], ["bad_data", "damaged"]]) {
      await evalJs(`window.__E2E_INSTALL_ERROR__ = ${JSON.stringify(code)}; ${updPill}.click()`);
      await sleep(80);
      await evalJs(`document.querySelector('[data-tool="update-now"]').click()`);
      await sleep(120);
      const shown = await evalJs(`${updConfirm}?.innerText || ""`);
      assert(shown.includes(words), `Suite 31: "${code}" must be explained, got: ${shown}`);
      await evalJs(`document.querySelector('[data-tool="update-later"]').click()`);
      await sleep(60);
    }
    // Self mode: while install_update is querying/downloading, confirm modal shows working text,
    // locks all buttons, ignores repeat clicks, and updates version if a newer release arrives.
    await evalJs(`window.__E2E_INSTALL_ERROR__ = null; window.__E2E_CALLS__ = []; window.__E2E_HOLD_CMD__ = "install_update"; ${updPill}.click()`);
    await sleep(80);
    await evalJs(`document.querySelector('[data-tool="update-now"]').click()`);
    await sleep(100);
    const selfBusy = await evalJs(`({
      text: ${updConfirm}?.innerText || "",
      nowDisabled: !!document.querySelector('[data-tool="update-now"]')?.disabled,
      laterDisabled: !!document.querySelector('[data-tool="update-later"]')?.disabled,
      closeDisabled: !!document.querySelector('[data-tool="update-confirm-close"]')?.disabled,
      held: typeof window.__E2E_RELEASE_CMD__ === "function"
    })`);
    assert(
      selfBusy.held &&
        selfBusy.text.includes("Updating to version 9.8.7") &&
        selfBusy.nowDisabled &&
        selfBusy.laterDisabled &&
        selfBusy.closeDisabled,
      `Suite 31 (self): confirm dialog must show busy status and lock buttons, got: ${JSON.stringify(selfBusy)}`
    );
    await evalJs(`document.querySelector('[data-tool="update-now"]').click()`);
    await sleep(60);
    assert((await evalJs(installCalls)) === 1, "Suite 31 (self): Update now must install exactly once");
    await emitUpdate({ state: "installing", new_version: "9.8.8" });
    await sleep(80);
    const selfUpdatedText = await evalJs(`${updConfirm}?.innerText || ""`);
    assert(
      selfUpdatedText.includes("Update to version 9.8.8") &&
        selfUpdatedText.includes("Updating to version 9.8.8"),
      `Suite 31 (self): confirm dialog must update version mid-install, got: ${selfUpdatedText}`
    );
    await evalJs(`window.__E2E_RELEASE_CMD__?.()`);
    await sleep(100);
    await evalJs(`document.querySelector('[data-tool="update-later"]')?.click()`);
    await emitUpdate({ state: "up_to_date", new_version: null });
    await sleep(100);
    assert(!(await evalJs(`!!${updPill}`)), "Suite 31: pill must disappear once nothing is waiting");

    // File menu: version, manual check, error text, on/off switch
    await evalJs(`document.querySelector('[data-ribbon-tab="home"]').click()`);
    await evalJs(`document.querySelector('[data-tool="file-tab"]').click()`);
    await sleep(150);
    await evalJs(`document.querySelector('[data-tool="backstage-update"]').click()`);
    await sleep(120);
    const panelText = `document.querySelector('[data-tool="update-panel"]')?.innerText || ""`;
    assert((await evalJs(panelText)).includes("0.2.3"), "Suite 31: panel must show the installed version");
    await evalJs(`window.__E2E_UPDATE_NEXT__ = { state: "error", error: "network" }; document.querySelector('[data-tool="update-check"]').click()`);
    await sleep(120);
    assert((await evalJs(panelText)).includes("Could not reach"), `Suite 31: network failure must be explained: ${await evalJs(panelText)}`);
    await evalJs(`window.__E2E_UPDATE_NEXT__ = { state: "ready", new_version: "9.8.7", error: null }; document.querySelector('[data-tool="update-check"]').click()`);
    await sleep(120);
    assert((await evalJs(panelText)).includes("9.8.7") && (await evalJs(`!!document.querySelector('[data-tool="update-panel-install"]')`)), "Suite 31: manual check must offer the new version");
    await evalJs(`window.__E2E_CALLS__ = []; document.querySelector('[data-tool="update-auto"]').click()`);
    await sleep(100);
    assert(await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'set_user_preferences' && c.args.autoUpdate === false)`), "Suite 31: switching automatic checks off must be saved");
    assert(!(await evalJs(`new RegExp("${viRe}").test(document.querySelector('[data-tool="update-panel"]').innerText)`)), "Suite 31: VI leak in EN update panel");

    // What's new: newest version open, older ones folded, the version in use marked, both languages
    await emitUpdate({ current_version: "1.0.3" });
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="whats-new-open"]').click()`);
    await sleep(80);
    const news = `(() => ({
      open: [...document.querySelectorAll('.whats-new-toggle[aria-expanded="true"]')].map(b => b.dataset.version),
      all: [...document.querySelectorAll('.whats-new-toggle')].map(b => b.dataset.version),
      current: document.querySelector('.whats-new-toggle .sig-status-badge')?.closest('button').dataset.version,
      headings: [...document.querySelectorAll('.whats-new-body h4')].map(h => h.innerText),
      lines: document.querySelectorAll('.whats-new-body li').length,
      text: document.querySelector('[data-tool="whats-new"]')?.innerText || ""
    }))()`;
    const newsEn = await evalJs(news);
    assert(
      newsEn.all.length > 2 && newsEn.open.length === 1 && newsEn.open[0] === newsEn.all[0] && newsEn.current === "1.0.3",
      `Suite 31: What's new must open the newest version and mark the one in use, got: ${JSON.stringify(newsEn)}`
    );
    assert(newsEn.headings.includes("New") && newsEn.lines > 0 && !new RegExp(viRe).test(newsEn.text), "Suite 31: VI leak in EN What's new");
    await evalJs(`document.querySelector('.whats-new-toggle[data-version="1.0.3"]').click()`);
    await evalJs(`document.querySelector('[data-tool="toggle-lang"]').click()`);
    await sleep(80);
    const newsVi = await evalJs(news);
    assert(newsVi.open.length === 2 && newsVi.headings.includes("Đã sửa") && newsVi.text.includes("Đang dùng"), `Suite 31: What's new must follow the language, got: ${JSON.stringify(newsVi)}`);
    await evalJs(`document.querySelector('[data-tool="toggle-lang"]').click(); document.querySelector('[data-tool="whats-new-back"]').click()`);
    await sleep(80);
    assert(await evalJs(`!!document.querySelector('[data-tool="update-panel"]')`), "Suite 31: What's new must go back to Updates");
    await emitUpdate({ current_version: "0.2.3" });

    // Service mode: due-gating on ready pill (hidden when auto+!due, shown when !auto or due),
    // quiet installing stays hidden on status bar, clicking due pill starts install directly,
    // File -> Updates uses the service-mode auto label, errors and toggles work as before.
    await evalJs(`document.querySelector('[data-tool="backstage-back"]')?.click()`);
    await sleep(100);
    await evalJs(`window.__E2E_CALLS__ = []; window.__E2E_INSTALL_ERROR__ = null`);
    await emitUpdate({ mode: "service", auto: true, reminders: true, state: "ready", new_version: "9.8.7", error: null, due: false, quiet: false });
    await sleep(100);
    assert(!(await evalJs(`!!${updPill}`)), "Suite 31 (service): ready pill must stay hidden when auto=true and due=false");
    await emitUpdate({ mode: "service", auto: false, reminders: true, state: "ready", new_version: "9.8.7", error: null, due: false, quiet: false });
    await sleep(100);
    assert((await evalJs(`${updPill}?.innerText || ""`)).includes("9.8.7"), "Suite 31 (service): ready pill must appear when auto=false");
    await emitUpdate({ mode: "service", auto: true, reminders: true, state: "ready", new_version: "9.8.7", error: null, due: true, quiet: false });
    await sleep(100);
    assert((await evalJs(`${updPill}?.innerText || ""`)).includes("9.8.7"), "Suite 31 (service): ready pill must appear when auto=true and due=true");

    // Quiet installing must not show on the status bar.
    await emitUpdate({ mode: "service", auto: true, reminders: true, state: "installing", new_version: "9.8.7", error: null, due: true, quiet: true });
    await sleep(80);
    assert(!(await evalJs(`!!${updPill}`)), "Suite 31 (service): quiet installing must not appear on the status bar");

    await emitUpdate({ mode: "service", auto: true, reminders: true, state: "ready", new_version: "9.8.7", error: null, due: true, quiet: false });
    await sleep(80);
    await evalJs(`${updPill}.click()`);
    await sleep(100);
    assert(!(await evalJs(`!!${updConfirm}`)), "Suite 31 (service): clicking pill must not open confirm dialog");
    assert((await evalJs(installCalls)) === 1, "Suite 31 (service): clicking pill must call install_update directly");
    assert(
      (await evalJs(`${updPill}?.dataset?.state === "installing"`)) &&
        (await evalJs(`${updPill}?.innerText || ""`)).includes("Updating to version 9.8.7"),
      `Suite 31 (service): pill must show installing state, got: ${await evalJs(`${updPill}?.innerText`)}`
    );

    // Open File -> Updates panel in service mode
    await evalJs(`document.querySelector('[data-tool="file-tab"]').click()`);
    await sleep(120);
    await evalJs(`document.querySelector('[data-tool="backstage-update"]').click()`);
    await sleep(100);
    assert(
      (await evalJs(panelText)).includes("Updating to version 9.8.7") &&
        (await evalJs(panelText)).includes("Download and install new versions automatically") &&
        (await evalJs(`!!document.querySelector('[data-tool="update-check"]')?.disabled`)),
      "Suite 31 (service): panel must show installing status, service auto label, and disable check button"
    );

    // Mid-install version jump: both status pill and File -> Updates panel show the newer version
    await emitUpdate({ state: "installing", new_version: "9.8.8", error: null });
    await sleep(80);
    assert(
      (await evalJs(panelText)).includes("Updating to version 9.8.8"),
      `Suite 31 (service): panel must update version mid-install, got: ${await evalJs(panelText)}`
    );
    assert(
      (await evalJs(`${updPill}?.innerText || ""`)).includes("Updating to version 9.8.8"),
      `Suite 31 (service): status pill must update version mid-install, got: ${await evalJs(`${updPill}?.innerText`)}`
    );

    // Network error in service mode must not claim up-to-date
    await emitUpdate({ state: "error", new_version: null, error: "network" });
    await sleep(80);
    const svcNetText = await evalJs(panelText);
    assert(
      svcNetText.includes("Could not reach") && !svcNetText.includes("latest version"),
      `Suite 31 (service): network error text mismatch: ${svcNetText}`
    );

    // Service error must show link to https://rustpdf.twan.io.vn/
    await emitUpdate({ state: "error", new_version: null, error: "service" });
    await sleep(80);
    const svcLinkHref = await evalJs(`document.querySelector('[data-tool="update-download-link"]')?.getAttribute('href')`);
    assert(svcLinkHref === "https://rustpdf.twan.io.vn/", `Suite 31 (service): missing download link, got: ${svcLinkHref}`);
    await evalJs(`window.__E2E_CALLS__ = []; document.querySelector('[data-tool="update-download-link"]').click()`);
    await sleep(80);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'open_external_url' && c.args.url === 'https://rustpdf.twan.io.vn/')`),
      "Suite 31 (service): clicking download link must invoke open_external_url"
    );

    // Auto-update and reminder checkboxes invoke set_auto_update and set_update_reminders
    await evalJs(`window.__E2E_CALLS__ = []; document.querySelector('[data-tool="update-auto"]').click()`);
    await sleep(80);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'set_auto_update' && c.args.on === false)`),
      "Suite 31 (service): auto checkbox must invoke set_auto_update"
    );
    await evalJs(`window.__E2E_CALLS__ = []; document.querySelector('[data-tool="update-reminders"]').click()`);
    await sleep(80);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'set_update_reminders' && c.args.on === false)`),
      "Suite 31 (service): reminders checkbox must invoke set_update_reminders"
    );
    assert(!(await evalJs(`new RegExp("${viRe}").test(document.querySelector('[data-tool="update-panel"]').innerText)`)), "Suite 31 (service): VI leak in EN update panel");
    await evalJs(`document.querySelector('[data-tool="backstage-back"]')?.click()`);
    await emitUpdate({ mode: "service", auto: true, reminders: true, state: "up_to_date", new_version: null, error: null });
    await sleep(80);
    console.log("SUITE 31 PASS: Automatic Updates (self + service modes: pill, confirmation, silent install, errors, toggles)");

    }
    if (await startPart("32-33")) {
    // =========================================================================
    // SUITE 32: Seamless Version Handoff (unsaved guard, modal/busy guard, error keeps tabs, --resume order)
    // =========================================================================

    const reloadAndWait = async (readyExpr, timeoutMs = 8000) => {
      const tok = ++navTokenSeq;
      await evalJs(`window.__E2E_PRE_RELOAD__ = ${tok}`);
      await send("Page.reload", { ignoreCache: true });
      return waitForCond(`window.__E2E_PRE_RELOAD__ !== ${tok} && (${readyExpr})`, timeoutMs);
    };

    // Start from a clean page in EN mode
    await evalJs(`localStorage.setItem("rustpdf_lang", "en"); localStorage.setItem("rustpdf_theme", "light"); localStorage.removeItem("__e2e_resume_tabs__");`);
    assert(await reloadAndWait(`!!document.querySelector('[data-tool="file-tab"]')`), "Suite 32: app did not mount after reload");

    // Open two saved PDFs with distinct page and zoom
    await evalJs(`window.dispatchEvent(new CustomEvent("rustpdf:open-external-files", { detail: ["C:\\\\Docs\\\\First.pdf"] }))`);
    assert(await waitForCond(`document.querySelectorAll('.doc-tab').length === 1`), "Suite 32: First.pdf did not open");
    // Move First.pdf to page 3 (0-indexed 2) and zoom 115%
    await evalJs(`(() => {
      const inp = document.querySelector('.status-page-input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(inp, '3');
      inp.dispatchEvent(new Event('input', { bubbles: true }));
      inp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      inp.blur();
    })()`);
    await evalJs(`document.querySelector('.status-zoom-btn[title*="Zoom In"]')?.click()`);
    await sleep(120);

    await evalJs(`window.dispatchEvent(new CustomEvent("rustpdf:open-external-files", { detail: ["C:\\\\Docs\\\\Second.pdf"] }))`);
    assert(await waitForCond(`document.querySelectorAll('.doc-tab').length === 2`), "Suite 32: Second.pdf did not open");
    // Move Second.pdf to page 2 (0-indexed 1)
    await evalJs(`(() => {
      const inp = document.querySelector('.status-page-input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(inp, '2');
      inp.dispatchEvent(new Event('input', { bubbles: true }));
      inp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      inp.blur();
    })()`);
    await sleep(120);

    // Make Second.pdf dirty (rotate page)
    await evalJs(`document.querySelector('[data-ribbon-tab="page"]').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="rotate-right"]')?.click()`);
    assert(await waitForCond(`document.querySelectorAll('.doc-tab')[1]?.innerText.includes('*')`), "Suite 32: Second.pdf should become dirty");

    // 1. Installed update MUST NOT switch while a tab is dirty
    await evalJs(`window.__E2E_CALLS__ = []`);
    await emitUpdate({ mode: "service", state: "installed", new_version: "9.8.7", error: null });
    assert(
      await waitForCond(`(document.querySelector('[data-tool="update-pill"]')?.innerText || "").includes("Save to switch")`),
      `Suite 32: waiting-for-save pill missing, got: ${await evalJs(`document.querySelector('[data-tool="update-pill"]')?.innerText`)}`
    );
    await sleep(2300);
    assert(
      (await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'switch_to_new_version').length`)) === 0,
      "Suite 32: switch_to_new_version must NOT be called while a tab has unsaved edits"
    );

    // 2. Save Second.pdf, then immediately open a modal -> must STILL wait while modal is open
    await evalJs(`document.querySelector('[data-tool="qat-save"]')?.click()`);
    assert(await waitForCond(`!document.querySelectorAll('.doc-tab')[1]?.innerText.includes('*')`), "Suite 32: Second.pdf should become clean after save");
    await evalJs(`document.querySelector('[data-tool="file-tab"]')?.click()`);
    assert(await waitForCond(`!!document.querySelector('.file-backstage')`), "Suite 32: backstage modal did not open");
    await sleep(2300);
    assert(
      (await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'switch_to_new_version').length`)) === 0,
      "Suite 32: switch_to_new_version must NOT be called while a dialog/backstage is open"
    );

    // 3. Close modal and start a long tracked command (search_smart held open) -> must wait while busy
    await evalJs(`window.__E2E_HOLD_CMD__ = "search_smart"; document.querySelector('[data-tool="backstage-back"]')?.click(); (() => {
      const inp = document.querySelector('.qat-search input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(inp, 'hello');
      inp.dispatchEvent(new Event('input', { bubbles: true }));
      inp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      inp.blur();
    })()`);
    assert(await waitForCond(`typeof window.__E2E_RELEASE_CMD__ === 'function'`), "Suite 32: held tracked command did not start");
    await sleep(2300);
    assert(
      (await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'switch_to_new_version').length`)) === 0,
      "Suite 32: switch_to_new_version must NOT be called while a long tracked command is running"
    );

    // 4a. Hold switch_to_new_version in flight: UI must be inert, clicks & shortcuts blocked,
    // overlay shown after 1s, and "changed" error must quietly retry without error toast.
    await evalJs(`window.__E2E_CALLS__ = []; window.__E2E_HOLD_CMD__ = "switch_to_new_version"; window.__E2E_SWITCH_ERROR__ = "changed"; window.__E2E_RELEASE_CMD__?.();`);
    assert(
      await waitForCond(`typeof window.__E2E_RELEASE_CMD__ === 'function'`, 5000),
      "Suite 32: held switch_to_new_version did not start"
    );
    assert(
      await evalJs(`document.querySelector('.app-shell')?.inert === true`),
      "Suite 32: .app-shell must be inert while status === 'switching'"
    );
    // Try clicking rotate-right via real mouse event and pressing Ctrl+S / ArrowLeft
    const rotBtnPt = await evalJs(`(() => { const r = document.querySelector('[data-tool="rotate-right"]')?.getBoundingClientRect(); return r ? { x: r.left + r.width / 2, y: r.top + r.height / 2 } : null; })()`);
    assert(rotBtnPt, "Suite 32: rotate-right button missing");
    await mouseMove(rotBtnPt.x, rotBtnPt.y, 0);
    await mouseDown(rotBtnPt.x, rotBtnPt.y);
    await mouseUp(rotBtnPt.x, rotBtnPt.y);
    await keyPress("s", "KeyS", 2 /* Ctrl */);
    await keyPress("ArrowLeft", "ArrowLeft");
    await sleep(150);
    assert(
      await evalJs(`
        !window.__E2E_CALLS__.some(c => c.cmd === 'rotate_pages' || c.cmd === 'save_doc') &&
        !document.querySelectorAll('.doc-tab')[1]?.innerText.includes('*')
      `),
      "Suite 32: clicks and shortcuts must be blocked while switching"
    );
    // Wait past 1 second for subtle switching overlay
    assert(
      await waitForCond(`(document.querySelector('[data-tool="handoff-switching-overlay"]')?.innerText || '').includes('9.8.7')`, 2500),
      "Suite 32: switching overlay did not appear after 1s"
    );
    // Release with "changed": overlay & inert clear, NO error toast, and useHandoff retries automatically
    await evalJs(`window.__E2E_CALLS__ = []; window.__E2E_RELEASE_CMD__?.();`);
    assert(
      await waitForCond(`document.querySelector('.app-shell')?.inert === false && !document.querySelector('[data-tool="handoff-switching-overlay"]')`, 2000),
      "Suite 32: inert/overlay must clear after 'changed'"
    );
    assert(
      await evalJs(`!(document.querySelector('.toast')?.innerText || '').includes('Could not switch') && document.querySelector('[data-tool="update-pill"]')?.dataset?.state !== 'switch-failed'`),
      "Suite 32: 'changed' must not show switch error toast or failed pill"
    );
    // Next automatic retry hits a real failure ("takeover_failed"): tabs stay intact + toast shown + no loop
    await evalJs(`window.__E2E_SWITCH_ERROR__ = "takeover_failed";`);
    assert(
      await waitForCond(`window.__E2E_CALLS__.filter(c => c.cmd === 'switch_to_new_version').length === 1`, 5000),
      "Suite 32: useHandoff must automatically retry after 'changed'"
    );
    assert(
      await waitForCond(`document.querySelectorAll('.doc-tab').length === 2 && !!(document.querySelector('.toast')?.innerText || '').includes('9.8.7')`, 2000),
      "Suite 32: failed handoff must keep both tabs and show error toast"
    );
    await sleep(2300);
    assert(
      (await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'switch_to_new_version').length`)) === 1,
      "Suite 32: failed handoff must not auto-retry in a loop"
    );

    // 5. Retry succeeds ONCE with exact paths, pages, zooms, and tab order
    await evalJs(`window.__E2E_SWITCH_ERROR__ = null; window.__E2E_CALLS__ = []; document.querySelector('[data-tool="update-pill"]')?.click()`);
    assert(
      await waitForCond(`window.__E2E_CALLS__.filter(c => c.cmd === 'switch_to_new_version').length === 1`, 5000),
      "Suite 32: retry did not invoke switch_to_new_version"
    );
    await sleep(700);
    const switchCalls = await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'switch_to_new_version')`);
    assert(switchCalls.length === 1, `Suite 32: switch_to_new_version must be called exactly once, got ${switchCalls.length}`);
    const sw = switchCalls[0].args;
    assert(
      sw.active === 1 &&
        sw.tabs.length === 2 &&
        sw.tabs[0].path === "C:\\Docs\\First.pdf" &&
        sw.tabs[0].page === 2 &&
        Math.abs(sw.tabs[0].zoom - 1.15) < 0.02 &&
        sw.tabs[1].path === "C:\\Docs\\Second.pdf" &&
        // search_smart jumped Second.pdf to its first match on page 4 (index 3); verifies fresh ref state
        sw.tabs[1].page === 3 &&
        Math.abs(sw.tabs[1].zoom - 1.0) < 0.02,
      `Suite 32: switch_to_new_version payload mismatch: ${JSON.stringify(sw)}`
    );
    assert(!(await evalJs(`new RegExp("${viRe}").test(document.body.innerText)`)), "Suite 32: VI leak in EN handoff UI");

    // 6. Launch with get_resume_tabs: active tab opens FIRST, window_ready precedes others,
    // remaining tabs preserve exact order, missing file shows toast without dropping other tabs.
    const resumeSpec = {
      active: 1,
      tabs: [
        { path: "C:\\Docs\\Alpha.pdf", password: null, page: 0, zoom: 1.0 },
        { path: "C:\\Docs\\Beta.pdf", password: null, page: 4, zoom: 1.3 },
        { path: "C:\\Docs\\missing-after-update.pdf", password: null, page: 0, zoom: 1.0 },
        { path: "C:\\Docs\\Gamma.pdf", password: null, page: 2, zoom: 0.9 },
      ],
    };
    await evalJs(`localStorage.setItem("__e2e_resume_tabs__", ${JSON.stringify(JSON.stringify(resumeSpec))})`);
    assert(
      await reloadAndWait(`document.querySelectorAll('.doc-tab').length === 3 && window.__E2E_CALLS__.some(c => c.cmd === 'window_ready')`, 8000),
      "Suite 32: resumed tabs did not finish loading"
    );
    const resumeCheck = await evalJs(`(() => {
      const calls = window.__E2E_CALLS__;
      const openCalls = calls.filter(c => c.cmd === 'open_pdf').map(c => c.args.path);
      const readyIdx = calls.findIndex(c => c.cmd === 'window_ready');
      const betaIdx = calls.findIndex(c => c.cmd === 'open_pdf' && c.args.path === 'C:\\\\Docs\\\\Beta.pdf');
      const alphaIdx = calls.findIndex(c => c.cmd === 'open_pdf' && c.args.path === 'C:\\\\Docs\\\\Alpha.pdf');
      const fontsIdx = calls.findIndex(c => c.cmd === 'list_system_fonts');
      const tabNames = Array.from(document.querySelectorAll('.doc-tab .doc-tab-title')).map(el => el.innerText.trim());
      const activeName = document.querySelector('.doc-tab.active')?.innerText || '';
      const pageVal = document.querySelector('.status-page-input')?.value || '';
      const zoomText = document.querySelector('.status-zoom-pct')?.innerText || '';
      const toastText = document.querySelector('.toast')?.innerText || '';
      return { openCalls, readyIdx, betaIdx, alphaIdx, fontsIdx, tabNames, activeName, pageVal, zoomText, toastText };
    })()`);
    assert(
      resumeCheck.openCalls[0] === "C:\\Docs\\Beta.pdf" &&
        resumeCheck.betaIdx >= 0 &&
        resumeCheck.readyIdx > resumeCheck.betaIdx &&
        resumeCheck.alphaIdx > resumeCheck.readyIdx &&
        resumeCheck.fontsIdx > resumeCheck.readyIdx &&
        resumeCheck.tabNames.join(",") === "Alpha.pdf,Beta.pdf,Gamma.pdf" &&
        resumeCheck.activeName.includes("Beta.pdf") &&
        resumeCheck.pageVal === "5" &&
        resumeCheck.zoomText === "130%" &&
        resumeCheck.toastText.includes("missing-after-update.pdf"),
      `Suite 32: resume startup check failed: ${JSON.stringify(resumeCheck)}`
    );
    assert(!(await evalJs(`new RegExp("${viRe}").test(document.body.innerText)`)), "Suite 32: VI leak in EN resumed app");

    // 7. Resume with 3 tabs while holding the 2nd open_pdf call: user edits active tab (dirty)
    // and opens an extra file before background tabs finish -> dirty '*' and extra file survive, order preserved.
    const resumeMergeSpec = {
      active: 1,
      tabs: [
        { path: "C:\\Docs\\ResA.pdf", password: null, page: 0, zoom: 1.0 },
        { path: "C:\\Docs\\ResB.pdf", password: null, page: 1, zoom: 1.0 },
        { path: "C:\\Docs\\ResC.pdf", password: null, page: 0, zoom: 1.0 },
      ],
    };
    await evalJs(`
      localStorage.setItem("__e2e_resume_tabs__", ${JSON.stringify(JSON.stringify(resumeMergeSpec))});
      localStorage.setItem("__e2e_hold_open_path__", "C:\\\\Docs\\\\ResA.pdf");
    `);
    assert(
      await reloadAndWait(`typeof window.__E2E_RELEASE_OPEN__ === 'function' && document.querySelectorAll('.doc-tab').length === 1`, 8000),
      "Suite 32: held 2nd resume open_pdf did not pause after active tab mounted"
    );
    // While ResA is still loading in the background, make active tab ResB dirty and open UserAdded.pdf
    await evalJs(`document.querySelector('[data-ribbon-tab="page"]').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="rotate-right"]')?.click()`);
    assert(
      await waitForCond(`document.querySelector('.doc-tab.active')?.innerText.includes('*')`, 2000),
      "Suite 32: ResB should become dirty while background resume tab is loading"
    );
    await evalJs(`window.dispatchEvent(new CustomEvent("rustpdf:open-external-files", { detail: ["C:\\\\Docs\\\\UserAdded.pdf"] }))`);
    assert(
      await waitForCond(`document.querySelectorAll('.doc-tab').length === 2`, 3000),
      "Suite 32: UserAdded.pdf did not open during background resume"
    );
    // Release held ResA -> ResA and ResC finish loading without wiping ResB's dirty flag or UserAdded.pdf
    await evalJs(`window.__E2E_RELEASE_OPEN__?.()`);
    assert(
      await waitForCond(`document.querySelectorAll('.doc-tab').length === 4`, 5000),
      `Suite 32: expected 4 tabs after background resume finished, got: ${await evalJs(`Array.from(document.querySelectorAll('.doc-tab .doc-tab-title')).map(e => e.innerText.trim()).join(',')`)}`
    );
    const mergeCheck = await evalJs(`(() => {
      const tabs = Array.from(document.querySelectorAll('.doc-tab')).map(el => ({
        title: (el.querySelector('.doc-tab-title')?.innerText || '').replace(/\\s*\\*$/, '').trim(),
        dirty: el.innerText.includes('*')
      }));
      return tabs;
    })()`);
    assert(
      mergeCheck.map(x => x.title).join(",") === "ResA.pdf,ResB.pdf,ResC.pdf,UserAdded.pdf" &&
        mergeCheck[1].dirty === true,
      `Suite 32: background resume overwrote live tab state: ${JSON.stringify(mergeCheck)}`
    );

    // 8. Resume drains pending Explorer double-click files (both with tabs and empty resume)
    // and registers open-external-files listener before calling get_startup_files.
    await evalJs(`
      localStorage.setItem("__e2e_resume_tabs__", ${JSON.stringify(JSON.stringify({ active: 0, tabs: [] }))});
      localStorage.setItem("__e2e_startup_files__", ${JSON.stringify(JSON.stringify(["C:\\Docs\\FromExplorer.pdf"]))});
    `);
    assert(
      await reloadAndWait(`document.querySelectorAll('.doc-tab').length === 1 && window.__E2E_CALLS__.some(c => c.cmd === 'get_startup_files')`, 8000),
      "Suite 32: empty resume did not drain queued Explorer startup files"
    );
    const startupDrainCheck = await evalJs(`(() => {
      const calls = window.__E2E_CALLS__;
      const listenIdx = calls.findIndex(c => c.cmd === 'plugin:event|listen' && c.args.event === 'open-external-files');
      const startupIdx = calls.findIndex(c => c.cmd === 'get_startup_files');
      const title = document.querySelector('.doc-tab .doc-tab-title')?.innerText.trim() || '';
      return { listenIdx, startupIdx, title };
    })()`);
    assert(
      startupDrainCheck.listenIdx >= 0 &&
        startupDrainCheck.startupIdx > startupDrainCheck.listenIdx &&
        startupDrainCheck.title === "FromExplorer.pdf",
      `Suite 32: startup drain order mismatch: ${JSON.stringify(startupDrainCheck)}`
    );

    // 8b. Launch with a file from Explorer: the window is asked for once the file is drawn, and the
    // start page never flashes up. Launch without files: the start page, then the window.
    await evalJs(`localStorage.setItem("__e2e_startup_files__", ${JSON.stringify(JSON.stringify(["C:\\Docs\\FromExplorer.pdf"]))})`);
    assert(
      await reloadAndWait(`document.querySelectorAll('.doc-tab').length === 1 && window.__E2E_CALLS__.some(c => c.cmd === 'window_ready')`, 8000),
      "Suite 32: launch with a file did not open it and ask for the window"
    );
    const launchCheck = await evalJs(`(() => {
      const at = (cmd) => window.__E2E_CALLS__.findIndex(c => c.cmd === cmd);
      return { opened: at('open_pdf'), ready: at('window_ready'), startPage: window.__E2E_START_PAGE_SEEN__, readyCalls: window.__E2E_CALLS__.filter(c => c.cmd === 'window_ready').length };
    })()`);
    assert(
      launchCheck.opened >= 0 && launchCheck.ready > launchCheck.opened && !launchCheck.startPage && launchCheck.readyCalls === 1,
      `Suite 32: the start page must not flash up before a file: ${JSON.stringify(launchCheck)}`
    );
    assert(
      await reloadAndWait(`!!document.querySelector('.welcome-screen') && window.__E2E_CALLS__.some(c => c.cmd === 'window_ready')`, 8000),
      "Suite 32: launch without files must show the start page"
    );

    // 9. Resume preserves Markdown view mode (md_view: "split")
    const mdResumeSpec = {
      active: 0,
      tabs: [
        { path: "C:\\Docs\\Design.md", password: null, page: 0, zoom: 1.0, md_view: "split" },
      ],
    };
    await evalJs(`localStorage.setItem("__e2e_resume_tabs__", ${JSON.stringify(JSON.stringify(mdResumeSpec))})`);
    assert(
      await reloadAndWait(`!!document.querySelector('.md-split-wrap.mode-split')`, 8000),
      "Suite 32: resumed Markdown tab did not restore split view mode"
    );

    // 10. Quiet automatic install (useQuietInstall): blocked by unsaved file, undo history, open dialog,
    // and get_auto_install_due=false; calls install_update({ auto: true }) once when eligible.
    await evalJs(`
      localStorage.setItem("rustpdf_lang", "en");
      localStorage.setItem("rustpdf_theme", "light");
      localStorage.setItem("__e2e_timer_scale__", "100");
      localStorage.removeItem("__e2e_resume_tabs__");
      localStorage.removeItem("__e2e_notice_version__");
    `);
    assert(
      await reloadAndWait(`!!document.querySelector('[data-tool="file-tab"]')`, 8000),
      "Suite 32 (quiet install): clean reload failed"
    );
    await evalJs(`window.dispatchEvent(new CustomEvent("rustpdf:open-external-files", { detail: ["C:\\\\Docs\\\\Quiet.pdf"] }))`);
    assert(
      await waitForCond(`document.querySelectorAll('.doc-tab').length === 1`),
      "Suite 32 (quiet install): Quiet.pdf did not open"
    );
    // Make tab dirty + has undo history
    await evalJs(`document.querySelector('[data-ribbon-tab="page"]').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="rotate-right"]')?.click()`);
    assert(
      await waitForCond(`document.querySelector('.doc-tab.active')?.innerText.includes('*')`),
      "Suite 32 (quiet install): Quiet.pdf should become dirty"
    );
    await evalJs(`window.__E2E_CALLS__ = []; window.__E2E_AUTO_INSTALL_DUE__ = true; window.__E2E_INSTALL_ERROR__ = null;`);
    await emitUpdate({ mode: "service", auto: true, reminders: true, state: "ready", new_version: "9.8.7", due: false, quiet: false, error: null });
    // 10a. Unsaved file -> set_window_busy(true), no install_update
    await sleep(650);
    assert(
      await evalJs(`window.__E2E_WINDOW_BUSY__ === true && window.__E2E_CALLS__.filter(c => c.cmd === 'install_update').length === 0`),
      "Suite 32 (quiet install): must not call install_update while a file has unsaved changes"
    );
    // 10b. Saved, but undo history still exists -> still busy, no install_update
    await evalJs(`document.querySelector('[data-tool="qat-save"]')?.click()`);
    assert(
      await waitForCond(`!document.querySelector('.doc-tab.active')?.innerText.includes('*')`),
      "Suite 32 (quiet install): Quiet.pdf did not save"
    );
    await evalJs(`window.__E2E_CALLS__ = []`);
    await sleep(650);
    assert(
      await evalJs(`window.__E2E_WINDOW_BUSY__ === true && window.__E2E_CALLS__.filter(c => c.cmd === 'install_update').length === 0`),
      "Suite 32 (quiet install): must not call install_update while undo history remains"
    );
    // Close dirty/undo tab and open a clean tab without undo history
    await evalJs(`document.querySelector('.doc-tab-close')?.click()`);
    assert(
      await waitForCond(`document.querySelectorAll('.doc-tab').length === 0`),
      "Suite 32 (quiet install): Quiet.pdf did not close"
    );
    await evalJs(`window.dispatchEvent(new CustomEvent("rustpdf:open-external-files", { detail: ["C:\\\\Docs\\\\Clean.pdf"] }))`);
    assert(
      await waitForCond(`document.querySelectorAll('.doc-tab').length === 1`),
      "Suite 32 (quiet install): Clean.pdf did not open"
    );
    // 10c. Open dialog (File Backstage) -> no install_update
    await evalJs(`document.querySelector('[data-tool="file-tab"]')?.click()`);
    assert(
      await waitForCond(`!!document.querySelector('.file-backstage')`),
      "Suite 32 (quiet install): File backstage did not open"
    );
    await evalJs(`window.__E2E_CALLS__ = []`);
    await sleep(650);
    assert(
      await evalJs(`window.__E2E_WINDOW_BUSY__ === true && window.__E2E_CALLS__.filter(c => c.cmd === 'install_update').length === 0`),
      "Suite 32 (quiet install): must not call install_update while a dialog is open"
    );
    // 10d. Close dialog, get_auto_install_due returns false -> busy clears, due polled, no install_update
    await evalJs(`window.__E2E_AUTO_INSTALL_DUE__ = false; window.__E2E_CALLS__ = []; document.querySelector('[data-tool="backstage-back"]')?.click()`);
    assert(
      await waitForCond(`!document.querySelector('.file-backstage')`),
      "Suite 32 (quiet install): File backstage did not close"
    );
    assert(
      await waitForCond(`window.__E2E_WINDOW_BUSY__ === false && window.__E2E_CALLS__.some(c => c.cmd === 'get_auto_install_due')`, 3000),
      "Suite 32 (quiet install): expected set_window_busy(false) and get_auto_install_due poll"
    );
    await sleep(450);
    assert(
      (await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'install_update').length`)) === 0,
      "Suite 32 (quiet install): must not call install_update when get_auto_install_due is false"
    );
    // 10e. get_auto_install_due returns true -> calls install_update({ auto: true }) exactly once
    await evalJs(`window.__E2E_CALLS__ = []; window.__E2E_AUTO_INSTALL_DUE__ = true;`);
    assert(
      await waitForCond(`window.__E2E_CALLS__.some(c => c.cmd === 'install_update')`, 3000),
      "Suite 32 (quiet install): install_update was not called when eligible"
    );
    await sleep(650);
    const quietInstCalls = await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'install_update')`);
    assert(
      quietInstCalls.length === 1 && quietInstCalls[0].args?.auto === true,
      `Suite 32 (quiet install): expected 1 install_update({ auto: true }), got: ${JSON.stringify(quietInstCalls)}`
    );
    // Leaving ready clears window busy
    await evalJs(`window.__E2E_CALLS__ = []`);
    await emitUpdate({ mode: "service", auto: true, reminders: true, state: "up_to_date", new_version: null, due: false, quiet: false, error: null });
    assert(
      await waitForCond(`window.__E2E_CALLS__.some(c => c.cmd === 'set_window_busy' && c.args.busy === false)`, 2000),
      "Suite 32 (quiet install): leaving ready must call set_window_busy(false)"
    );

    // 11. Quiet handoff (installed + quiet: true): waits silently while machine is not idle
    // (status bar stays empty), switches once get_machine_idle returns true, and stays silent on failure.
    await evalJs(`window.__E2E_TIMER_SCALE__ = 1; localStorage.removeItem("__e2e_timer_scale__"); window.__E2E_MACHINE_IDLE__ = false; window.__E2E_SWITCH_ERROR__ = null; window.__E2E_CALLS__ = [];`);
    await emitUpdate({ mode: "service", auto: true, reminders: true, state: "installed", new_version: "9.8.7", due: false, quiet: true, error: null });
    await sleep(2400);
    const quietNotIdle = await evalJs(`({
      switches: window.__E2E_CALLS__.filter(c => c.cmd === 'switch_to_new_version').length,
      idleChecks: window.__E2E_CALLS__.filter(c => c.cmd === 'get_machine_idle').length,
      pill: !!document.querySelector('[data-tool="update-pill"]'),
      toast: document.querySelector('.toast')?.innerText || ""
    })`);
    assert(
      quietNotIdle.switches === 0 &&
        quietNotIdle.idleChecks >= 1 &&
        !quietNotIdle.pill &&
        !quietNotIdle.toast,
      `Suite 32 (quiet handoff): must wait silently when machine is not idle, got: ${JSON.stringify(quietNotIdle)}`
    );
    // Machine becomes idle -> switch_to_new_version is called
    await evalJs(`window.__E2E_MACHINE_IDLE__ = true`);
    assert(
      await waitForCond(`window.__E2E_CALLS__.filter(c => c.cmd === 'switch_to_new_version').length === 1`, 3000),
      "Suite 32 (quiet handoff): must call switch_to_new_version once machine is idle"
    );
    // Quiet switch failure stays silent (no toast, no retry pill)
    await emitUpdate({ mode: "service", auto: true, reminders: true, state: "up_to_date", new_version: null, due: false, quiet: false, error: null });
    await sleep(350);
    await evalJs(`window.__E2E_SWITCH_ERROR__ = "takeover_failed"; window.__E2E_CALLS__ = [];`);
    await emitUpdate({ mode: "service", auto: true, reminders: true, state: "installed", new_version: "9.8.8", due: false, quiet: true, error: null });
    assert(
      await waitForCond(`window.__E2E_CALLS__.filter(c => c.cmd === 'switch_to_new_version').length === 1`, 4000),
      "Suite 32 (quiet handoff): expected switch_to_new_version attempt for quiet failure check"
    );
    await sleep(200);
    assert(
      await evalJs(`!document.querySelector('[data-tool="update-pill"]') && !(document.querySelector('.toast')?.innerText || '').includes('9.8.8')`),
      "Suite 32 (quiet handoff): failed quiet handoff must stay silent with empty status bar and no toast"
    );
    await evalJs(`window.__E2E_SWITCH_ERROR__ = null; window.__E2E_MACHINE_IDLE__ = false;`);

    // 12. UpdateNotice: not called before first input; on first input shows exact text, calls once,
    // auto-hides after 20s (scaled in EN test), zero VI leak in EN; captures VI light & dark 1366x768 shots.
    await evalJs(`
      localStorage.setItem("rustpdf_lang", "en");
      localStorage.setItem("rustpdf_theme", "light");
      localStorage.setItem("__e2e_notice_version__", "1.0.4");
      localStorage.setItem("__e2e_timer_scale__", "50");
    `);
    assert(
      await reloadAndWait(`!!document.querySelector('[data-tool="file-tab"]')`, 8000),
      "Suite 32 (notice EN): reload failed"
    );
    await sleep(250);
    assert(
      await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'take_update_notice').length === 0 && !document.querySelector('[data-tool="update-notice"]')`),
      "Suite 32 (notice EN): take_update_notice must not be called before first user input"
    );
    // A window that appears under a resting pointer gets a mouse move although nobody is there.
    await evalJs(`window.__E2E_MACHINE_IDLE__ = true`);
    await mouseMove(230, 230);
    await sleep(200);
    assert(
      await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'take_update_notice').length === 0`),
      "Suite 32 (notice EN): the notice must wait until somebody is at the computer"
    );
    await evalJs(`window.__E2E_MACHINE_IDLE__ = false`);
    await mouseMove(240, 240);
    assert(
      await waitForCond(`!!document.querySelector('[data-tool="update-notice"]')`, 2000),
      "Suite 32 (notice EN): update notice did not appear on first input"
    );
    const noticeEn = await evalJs(`(() => {
      const el = document.querySelector('[data-tool="update-notice"]');
      return {
        text: el?.textContent || "",
        role: el?.getAttribute("role"),
        cursor: el ? getComputedStyle(el).cursor : "",
        hasSvg: !!el?.querySelector("svg")
      };
    })()`);
    assert(
      noticeEn.text === "Updated to version\u00A01.0.4" &&
        noticeEn.role === "status" &&
        noticeEn.cursor === "default" &&
        noticeEn.hasSvg &&
        !(await evalJs(`new RegExp("${viRe}").test(document.querySelector('[data-tool="update-notice"]')?.textContent || "")`)),
      `Suite 32 (notice EN): notice mismatch: ${JSON.stringify(noticeEn)}`
    );
    // Further input must not call take_update_notice a second time
    await keyPress("a", "KeyA");
    await mouseWheel(240, 240, 120);
    await sleep(100);
    assert(
      (await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'take_update_notice').length`)) === 1,
      "Suite 32 (notice EN): take_update_notice must be called only once"
    );
    // Notice auto-hides after 20s (400ms at scale 50)
    assert(
      await waitForCond(`!document.querySelector('[data-tool="update-notice"]')`, 2500),
      "Suite 32 (notice EN): update notice did not auto-hide"
    );

    // Vietnamese Light & Dark status bar screenshots at 1366x768
    await send("Emulation.setDeviceMetricsOverride", {
      width: 1366,
      height: 768,
      deviceScaleFactor: 1,
      mobile: false,
    });
    for (const [theme, shotName, mx, my] of [
      ["light", "update-notice-vi-light.png", 300, 300],
      ["dark", "update-notice-vi-dark.png", 320, 310],
    ]) {
      await evalJs(`
        localStorage.setItem("rustpdf_lang", "vi");
        localStorage.setItem("rustpdf_theme", ${JSON.stringify(theme)});
        localStorage.setItem("__e2e_backend_prefs__", ${JSON.stringify(JSON.stringify({ theme, lang: "vi" }))});
        localStorage.setItem("__e2e_notice_version__", "1.0.4");
        localStorage.removeItem("__e2e_timer_scale__");
      `);
      assert(
        await reloadAndWait(`document.documentElement.lang === "vi" && document.documentElement.getAttribute("data-theme") === ${JSON.stringify(theme)} && !!document.querySelector('[data-tool="file-tab"]')`, 8000),
        `Suite 32 (notice VI ${theme}): reload failed`
      );
      await mouseMove(mx, my);
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="update-notice"]')`, 2000),
        `Suite 32 (notice VI ${theme}): notice did not appear`
      );
      const viNoticeText = await evalJs(`document.querySelector('[data-tool="update-notice"]')?.textContent || ""`);
      assert(
        viNoticeText === "Đã cập nhật lên bản\u00A01.0.4",
        `Suite 32 (notice VI ${theme}): expected VI notice text, got: ${JSON.stringify(viNoticeText)}`
      );
      const barClip = await evalJs(`(() => {
        const r = document.querySelector('.status-bar')?.getBoundingClientRect();
        if (!r) return null;
        const y = Math.max(0, Math.floor(r.top - 24));
        return { x: 0, y, width: 1366, height: Math.max(1, 768 - y), scale: 1 };
      })()`);
      if (barClip) {
        await captureShot(shotName, barClip);
      }
    }

    // Restore viewport and EN/light defaults before Suite 33
    await send("Emulation.setDeviceMetricsOverride", {
      width: 1360,
      height: 860,
      deviceScaleFactor: 1,
      mobile: false,
    });
    await evalJs(`
      localStorage.setItem("rustpdf_lang", "en");
      localStorage.setItem("rustpdf_theme", "light");
      localStorage.setItem("__e2e_backend_prefs__", JSON.stringify({ theme: "light", lang: "en" }));
      localStorage.removeItem("__e2e_notice_version__");
      localStorage.removeItem("__e2e_timer_scale__");
    `);
    console.log("SUITE 32 PASS: Seamless Version Handoff (unsaved/modal/busy guards, switching lock, non-destructive resume merge, Explorer drain, Markdown md_view, quiet install, quiet handoff, update notice)");

    // =========================================================================
    // SUITE 33: Update Reminder Window (shared 380x188 template: 5 states x VI/EN x Light/Dark, layout metrics, Esc, mid-install version jump)
    // =========================================================================
    await send("Emulation.setDeviceMetricsOverride", {
      width: 380,
      height: 188,
      deviceScaleFactor: 1,
      mobile: false,
    });
    const openPromptWith = async (cfg) => {
      await evalJs(`localStorage.setItem("__e2e_prompt_cfg__", ${JSON.stringify(JSON.stringify(cfg))})`);
      assert(await navigateAndWait(`${APP_URL}update.html`, `!!document.querySelector('[data-tool="prompt-title"]') && document.querySelector('.cn-app img')?.naturalWidth > 0`, 8000), "Suite 33: update.html did not render");
    };
    const assertPromptLayout = async (label, { lang, theme, title, body, buttons, progress }) => {
      const m = await evalJs(`(() => {
        const main = document.querySelector("main.cn");
        const app = document.querySelector(".cn-app");
        const img = document.querySelector(".cn-app img");
        const brand = document.querySelector(".cn-app span");
        const h1 = document.querySelector('[data-tool="prompt-title"]');
        const p = document.querySelector('[data-tool="prompt-text"]');
        const prog = document.querySelector('[data-tool="prompt-progress"]');
        const btns = Array.from(document.querySelectorAll(".cn-nut button"));
        const links = document.querySelectorAll("a").length;
        const dlLink = !!document.querySelector('[data-tool="prompt-download-link"]');
        const r = (el) => {
          if (!el) return null;
          const b = el.getBoundingClientRect();
          return {
            left: b.left, top: b.top, right: b.right, bottom: b.bottom, width: b.width, height: b.height,
            sw: el.scrollWidth, cw: el.clientWidth, sh: el.scrollHeight, ch: el.clientHeight
          };
        };
        const mainCs = main ? getComputedStyle(main) : null;
        return {
          hasMain: !!main,
          nen: main?.getAttribute("data-nen"),
          themeAttr: document.documentElement.getAttribute("data-theme"),
          htmlBg: getComputedStyle(document.documentElement).backgroundColor,
          bodyBg: getComputedStyle(document.body).backgroundColor,
          borderTop: mainCs?.borderTopWidth,
          mainRect: r(main),
          imgOk: !!img && img.complete && img.naturalWidth > 0 && img.getAttribute("src") === "/rustpdf.png",
          brandText: brand?.innerText || "",
          dragOk:
            main?.hasAttribute("data-tauri-drag-region") &&
            app?.hasAttribute("data-tauri-drag-region") &&
            img?.hasAttribute("data-tauri-drag-region") &&
            brand?.hasAttribute("data-tauri-drag-region") &&
            h1?.hasAttribute("data-tauri-drag-region") &&
            btns.every((b) => !b.hasAttribute("data-tauri-drag-region")),
          titleText: h1?.innerText || "",
          titleRect: r(h1),
          hasBody: !!p,
          bodyText: p?.innerText || "",
          bodyRect: r(p),
          hasProg: !!prog,
          progRect: r(prog),
          btns: btns.map((b) => ({
            text: b.innerText,
            primary: b.classList.contains("chinh"),
            rect: r(b)
          })),
          links,
          dlLink,
          fullText: document.body.innerText
        };
      })()`);
      const expNen = theme === "dark" ? "toi" : "sang";
      const expBg = theme === "dark" ? "rgb(32, 36, 44)" : "rgb(255, 255, 255)";
      assert(m.hasMain && m.nen === expNen && m.themeAttr === theme, `${label}: theme/nen mismatch ${JSON.stringify(m)}`);
      assert(m.htmlBg === expBg && m.bodyBg === expBg, `${label}: html/body bg mismatch (${m.htmlBg} / ${m.bodyBg})`);
      assert(m.borderTop === "0px", `${label}: .cn border must be 0px, got ${m.borderTop}`);
      assert(
        Math.abs(m.mainRect.width - 380) <= 0.5 &&
          Math.abs(m.mainRect.height - 188) <= 0.5 &&
          m.mainRect.sw <= m.mainRect.cw + 0.5 &&
          m.mainRect.sh <= m.mainRect.ch + 0.5,
        `${label}: main 380x188 / overflow check failed: ${JSON.stringify(m.mainRect)}`
      );
      assert(m.imgOk && m.brandText === "RustPDF" && m.dragOk, `${label}: brand/logo/drag check failed: ${JSON.stringify(m)}`);
      assert(m.links === 0 && !m.dlLink, `${label}: prompt must not render links`);
      assert(m.titleText === title, `${label}: title mismatch: got ${JSON.stringify(m.titleText)}, expected ${JSON.stringify(title)}`);
      assert(
        m.titleRect.height <= 30 &&
          m.titleRect.sw <= m.titleRect.cw + 1 &&
          m.titleRect.left >= 0 &&
          m.titleRect.right <= 380.5 &&
          m.titleRect.top >= 0 &&
          m.titleRect.bottom <= 188.5,
        `${label}: title must be single-line and unclipped: ${JSON.stringify(m.titleRect)}`
      );
      if (body) {
        assert(
          m.hasBody &&
            m.bodyText === body &&
            m.bodyRect.sw <= m.bodyRect.cw + 1 &&
            m.bodyRect.sh <= m.bodyRect.ch + 1 &&
            m.bodyRect.right <= 380.5 &&
            m.bodyRect.bottom <= 188.5,
          `${label}: body mismatch or clipped: ${JSON.stringify({ bodyText: m.bodyText, bodyRect: m.bodyRect })}`
        );
      } else {
        assert(!m.hasBody, `${label}: unexpected body paragraph "${m.bodyText}"`);
      }
      if (progress) {
        assert(m.hasProg && m.btns.length === 0, `${label}: busy must show progress bar and no buttons`);
        assert(
          Math.abs(m.progRect.width - 344) <= 1.5 && m.progRect.left >= 17 && m.progRect.right <= 363,
          `${label}: progress bar must span full inner width (344px), got ${JSON.stringify(m.progRect)}`
        );
      } else {
        assert(!m.hasProg && m.btns.length === buttons.length, `${label}: button count mismatch (${m.btns.length} vs ${buttons.length})`);
        for (let i = 0; i < buttons.length; i++) {
          const b = m.btns[i];
          assert(b.text === buttons[i], `${label}: button[${i}] text "${b.text}" !== "${buttons[i]}"`);
          assert(b.primary === (i === buttons.length - 1), `${label}: button[${i}] primary class mismatch`);
          assert(
            b.rect.sw <= b.rect.cw + 1 && b.rect.sh <= b.rect.ch + 1 && b.rect.bottom <= 188.5,
            `${label}: button[${i}] clipped: ${JSON.stringify(b.rect)}`
          );
        }
        if (buttons.length === 2) {
          const [b0, b1] = m.btns;
          assert(
            Math.abs(b0.rect.width - b1.rect.width) <= 1.0,
            `${label}: two buttons must have equal width (${b0.rect.width} vs ${b1.rect.width})`
          );
          assert(
            Math.abs(b1.rect.right - b0.rect.left - 344) <= 1.5,
            `${label}: two buttons must span full inner width (344px), got ${b1.rect.right - b0.rect.left}`
          );
        } else {
          assert(
            Math.abs(m.btns[0].rect.width - 344) <= 1.5,
            `${label}: single button must span full inner width (344px), got ${m.btns[0].rect.width}`
          );
        }
      }
      if (lang === "en") {
        assert(!new RegExp(viRe).test(m.fullText), `${label}: VI leak in EN prompt: ${m.fullText}`);
      }
    };

    // Matrix: all 5 states x VI/EN x light/dark at 380 x 188
    for (const lang of ["vi", "en"]) {
      const copy =
        lang === "vi"
          ? {
              offerTitle: "Có bản mới\u00A01.0.3",
              offerBody: "Phiên bản hiện tại:\u00A01.0.2",
              offerBtns: ["Nhắc sau", "Cập nhật ngay"],
              busyTitle: "Đang cập nhật lên bản\u00A01.0.3…",
              busyBody: "Có thể tiếp tục làm việc trong khi cập nhật.",
              doneTitle: "Đã cập nhật lên bản\u00A01.0.3",
              doneBtns: ["Đóng", "Mở app"],
              errTitle: "Cập nhật không thành công",
              noOpenTitle: "Không mở được app",
              noOpenBody: "Mở RustPDF từ Start menu.",
              closeBtn: ["Đóng"],
            }
          : {
              offerTitle: "New version\u00A01.0.3 available",
              offerBody: "Current version:\u00A01.0.2",
              offerBtns: ["Remind later", "Update now"],
              busyTitle: "Updating to version 1.0.3…",
              busyBody: "You can keep working while updating.",
              doneTitle: "Updated to version\u00A01.0.3",
              doneBtns: ["Close", "Open app"],
              errTitle: "Update failed",
              noOpenTitle: "Could not open the app",
              noOpenBody: "Open RustPDF from the Start menu.",
              closeBtn: ["Close"],
            };
      for (const theme of ["light", "dark"]) {
        const tag = `Suite 33 (${lang}/${theme})`;
        // 1) offer
        await openPromptWith({ current: "1.0.2", version: "1.0.3", in_app: false, lang, theme });
        await assertPromptLayout(`${tag} offer`, {
          lang,
          theme,
          title: copy.offerTitle,
          body: copy.offerBody,
          buttons: copy.offerBtns,
          progress: false,
        });
        assert(
          await waitForCond(`(window.__E2E_READY_TITLE__ || "").includes("1.0.3")`, 2000),
          `${tag}: prompt_ready must fire only after title is drawn`
        );
        // 2) busy
        await evalJs(`window.__E2E_HOLD_CMD__ = "prompt_update"; window.__E2E_CALLS__ = []; document.querySelector('[data-tool="prompt-update"]').click()`);
        assert(
          await waitForCond(`!!document.querySelector('[data-tool="prompt-progress"]') && typeof window.__E2E_RELEASE_CMD__ === 'function'`, 3000),
          `${tag}: progress bar did not appear`
        );
        await assertPromptLayout(`${tag} busy`, {
          lang,
          theme,
          title: copy.busyTitle,
          body: copy.busyBody,
          buttons: [],
          progress: true,
        });
        // 3) done
        await evalJs(`window.__E2E_RELEASE_CMD__?.()`);
        assert(
          await waitForCond(`!!document.querySelector('[data-tool="prompt-open-app"]') && !!document.querySelector('[data-tool="prompt-close"]')`, 3000),
          `${tag}: done buttons did not appear`
        );
        await assertPromptLayout(`${tag} done`, {
          lang,
          theme,
          title: copy.doneTitle,
          body: "",
          buttons: copy.doneBtns,
          progress: false,
        });
        // 4) noopen (prompt_open_app fails)
        await evalJs(`localStorage.setItem("__e2e_prompt_cfg__", ${JSON.stringify(JSON.stringify({ current: "1.0.2", version: "1.0.3", in_app: false, lang, theme, failOpenApp: "spawn_failed" }))}); document.querySelector('[data-tool="prompt-open-app"]').click()`);
        assert(
          await waitForCond(`(document.querySelector('[data-tool="prompt-title"]')?.innerText || "") === ${JSON.stringify(copy.noOpenTitle)}`, 3000),
          `${tag}: failed prompt_open_app must show noopen state`
        );
        await assertPromptLayout(`${tag} noopen`, {
          lang,
          theme,
          title: copy.noOpenTitle,
          body: copy.noOpenBody,
          buttons: copy.closeBtn,
          progress: false,
        });
        // 5) error (prompt_update fails)
        await openPromptWith({ current: "1.0.2", version: "1.0.3", in_app: false, lang, theme, failCode: "service" });
        await evalJs(`document.querySelector('[data-tool="prompt-update"]').click()`);
        assert(
          await waitForCond(`(document.querySelector('[data-tool="prompt-title"]')?.innerText || "") === ${JSON.stringify(copy.errTitle)}`, 3000),
          `${tag}: failed prompt_update must show error state`
        );
        await assertPromptLayout(`${tag} error`, {
          lang,
          theme,
          title: copy.errTitle,
          body: "",
          buttons: copy.closeBtn,
          progress: false,
        });
      }
    }

    // Esc behaviour across all 5 states + Remind later click + Open app click
    await openPromptWith({ current: "1.0.2", version: "1.0.3", in_app: false, lang: "vi", theme: "light" });
    await evalJs(`window.__E2E_CALLS__ = []; document.querySelector('[data-tool="prompt-later"]').click()`);
    assert(
      await waitForCond(`window.__E2E_CALLS__.some(c => c.cmd === 'prompt_later')`, 2000),
      "Suite 33: clicking Remind later must invoke prompt_later"
    );
    await evalJs(`window.__E2E_CALLS__ = []`);
    await keyPress("Escape", "Escape");
    assert(
      await waitForCond(`window.__E2E_CALLS__.some(c => c.cmd === 'prompt_later')`, 2000),
      "Suite 33: Esc on offer must invoke prompt_later"
    );
    await evalJs(`window.__E2E_HOLD_CMD__ = "prompt_update"; window.__E2E_CALLS__ = []; document.querySelector('[data-tool="prompt-update"]').click()`);
    assert(
      await waitForCond(`!!document.querySelector('[data-tool="prompt-progress"]') && typeof window.__E2E_RELEASE_CMD__ === 'function'`, 3000),
      "Suite 33: Esc busy setup failed"
    );
    await evalJs(`window.__E2E_CALLS__ = []`);
    await keyPress("Escape", "Escape");
    await sleep(120);
    assert(
      await evalJs(`!window.__E2E_CALLS__.some(c => c.cmd === 'prompt_later' || c.cmd === 'prompt_close')`),
      "Suite 33: Esc while busy must do nothing"
    );
    await evalJs(`window.__E2E_RELEASE_CMD__?.()`);
    assert(
      await waitForCond(`!!document.querySelector('[data-tool="prompt-open-app"]')`, 3000),
      "Suite 33: done state did not appear"
    );
    await evalJs(`window.__E2E_CALLS__ = []`);
    await keyPress("Escape", "Escape");
    assert(
      await waitForCond(`window.__E2E_CALLS__.some(c => c.cmd === 'prompt_close')`, 2000),
      "Suite 33: Esc on done must invoke prompt_close"
    );
    await evalJs(`window.__E2E_CALLS__ = []; document.querySelector('[data-tool="prompt-open-app"]').click()`);
    assert(
      await waitForCond(`window.__E2E_CALLS__.some(c => c.cmd === 'prompt_open_app')`, 2000),
      "Suite 33: clicking Open app must invoke prompt_open_app"
    );
    await evalJs(`localStorage.setItem("__e2e_prompt_cfg__", ${JSON.stringify(JSON.stringify({ current: "1.0.2", version: "1.0.3", in_app: false, lang: "vi", theme: "light", failOpenApp: "spawn_failed" }))}); document.querySelector('[data-tool="prompt-open-app"]').click()`);
    assert(
      await waitForCond(`(document.querySelector('[data-tool="prompt-title"]')?.innerText || "") === "Không mở được app"`, 2000),
      "Suite 33: noopen state did not appear for Esc check"
    );
    await evalJs(`window.__E2E_CALLS__ = []`);
    await keyPress("Escape", "Escape");
    assert(
      await waitForCond(`window.__E2E_CALLS__.some(c => c.cmd === 'prompt_close')`, 2000),
      "Suite 33: Esc on noopen must invoke prompt_close"
    );
    await openPromptWith({ current: "1.0.2", version: "1.0.3", in_app: false, lang: "vi", theme: "light", failCode: "service" });
    await evalJs(`document.querySelector('[data-tool="prompt-update"]').click()`);
    assert(
      await waitForCond(`(document.querySelector('[data-tool="prompt-title"]')?.innerText || "") === "Cập nhật không thành công"`, 2000),
      "Suite 33: error state did not appear for Esc check"
    );
    await evalJs(`window.__E2E_CALLS__ = []`);
    await keyPress("Escape", "Escape");
    assert(
      await waitForCond(`window.__E2E_CALLS__.some(c => c.cmd === 'prompt_close')`, 2000),
      "Suite 33: Esc on error must invoke prompt_close"
    );

    // Mid-install version jump: standalone (in_app: false)
    await openPromptWith({ current: "1.0.2", version: "9.8.7", in_app: false, lang: "en", theme: "light" });
    await evalJs(`window.__E2E_HOLD_CMD__ = "prompt_update"; window.__E2E_CALLS__ = []; document.querySelector('[data-tool="prompt-update"]').click()`);
    assert(
      await waitForCond(`!!document.querySelector('[data-tool="prompt-progress"]') && typeof window.__E2E_RELEASE_CMD__ === 'function'`, 3000),
      "Suite 33 (standalone): progress bar did not appear"
    );
    assert(
      (await evalJs(`document.querySelector('[data-tool="prompt-title"]')?.innerText || ""`)).includes("Updating to version 9.8.7"),
      "Suite 33 (standalone): initial busy title must name 9.8.7"
    );
    await evalJs(`localStorage.setItem("__e2e_prompt_cfg__", ${JSON.stringify(JSON.stringify({ current: "1.0.2", version: "9.8.8", in_app: false, lang: "en", theme: "light" }))})`);
    assert(
      await waitForCond(`(document.querySelector('[data-tool="prompt-title"]')?.innerText || "").includes("Updating to version 9.8.8")`, 3000),
      `Suite 33 (standalone): busy title must update to 9.8.8 mid-install, got: ${await evalJs(`document.querySelector('[data-tool="prompt-title"]')?.innerText`)}`
    );
    await evalJs(`window.__E2E_RELEASE_CMD__?.()`);
    assert(
      await waitForCond(`(document.querySelector('[data-tool="prompt-title"]')?.innerText || "").includes("Updated to version\\u00A09.8.8")`, 3000),
      "Suite 33 (standalone): done title must show 9.8.8"
    );

    // Mid-install version jump: in-app (in_app: true)
    await openPromptWith({ current: "1.0.2", version: "9.8.7", mode: "service", in_app: true, busy: false, installed: false, lang: "en", theme: "light" });
    await evalJs(`window.__E2E_CALLS__ = []; localStorage.setItem("__e2e_prompt_cfg__", ${JSON.stringify(JSON.stringify({ current: "1.0.2", version: "9.8.7", mode: "service", in_app: true, busy: true, installed: false, lang: "en", theme: "light" }))}); document.querySelector('[data-tool="prompt-update"]').click()`);
    assert(
      await waitForCond(`(document.querySelector('[data-tool="prompt-title"]')?.innerText || "").includes("Updating to version 9.8.7")`, 3000),
      "Suite 33 (in-app): initial busy title must name 9.8.7"
    );
    await evalJs(`localStorage.setItem("__e2e_prompt_cfg__", ${JSON.stringify(JSON.stringify({ current: "1.0.2", version: "9.8.8", mode: "service", in_app: true, busy: true, installed: false, lang: "en", theme: "light" }))})`);
    assert(
      await waitForCond(`(document.querySelector('[data-tool="prompt-title"]')?.innerText || "").includes("Updating to version 9.8.8")`, 3000),
      `Suite 33 (in-app): busy title must update to 9.8.8 mid-install, got: ${await evalJs(`document.querySelector('[data-tool="prompt-title"]')?.innerText`)}`
    );
    await evalJs(`localStorage.setItem("__e2e_prompt_cfg__", ${JSON.stringify(JSON.stringify({ current: "1.0.2", version: "9.8.8", mode: "service", in_app: true, busy: false, installed: true, lang: "en", theme: "light" }))})`);
    assert(
      await waitForCond(`window.__E2E_CALLS__.some(c => c.cmd === 'prompt_close')`, 3000),
      "Suite 33 (in-app): reminder must close once installed becomes true"
    );

    await evalJs(`localStorage.removeItem("__e2e_prompt_cfg__")`);
    await send("Emulation.setDeviceMetricsOverride", {
      width: 1360,
      height: 860,
      deviceScaleFactor: 1,
      mobile: false,
    });
    console.log("SUITE 33 PASS: Update Reminder Window (shared 380x188 template: 5 states x VI/EN x Light/Dark, layout/overflow/Esc, mid-install version jump)");

    }
    if (await startPart("34-34")) {
    // =========================================================================
    // SUITE 34: Unified Delayed Tooltips (0.7s rest delay, jitter >3px, click/wheel/key hide, disabled, live lang, viewport bounds)
    // =========================================================================
    const s34Start = Date.now();
    await evalJs(`
      localStorage.setItem("rustpdf_lang", "en");
      localStorage.setItem("rustpdf_theme", "light");
      localStorage.removeItem("__e2e_resume_tabs__");
      localStorage.removeItem("__e2e_startup_files__");
    `);
    assert(await navigateAndWait(APP_URL, `!!document.querySelector('[data-tool="file-tab"]')`, 8000), "Suite 34: app did not mount");
    await evalJs(`window.dispatchEvent(new CustomEvent("rustpdf:open-external-files", { detail: ["C:\\\\Docs\\\\TooltipTest.pdf"] }))`);
    assert(
      await waitForCond(`document.querySelectorAll('.doc-tab').length === 1 && !!document.querySelector('[data-tool="zoom-in"]:not([disabled])')`, 5000),
      "Suite 34: TooltipTest.pdf did not open"
    );
    await ensureDrawing();

    const getTip = () => evalJs(`(() => {
      const el = document.querySelector('.app-tooltip');
      if (!el) return { exists: false, visible: false, opacity: 0, text: '', pointerEvents: '', rect: null, vw: window.innerWidth, vh: window.innerHeight };
      const cs = getComputedStyle(el);
      const opacity = parseFloat(cs.opacity) || 0;
      const visible = el.classList.contains('visible') && cs.visibility !== 'hidden' && opacity > 0;
      const r = el.getBoundingClientRect();
      return {
        exists: true,
        visible,
        hasVisibleClass: el.classList.contains('visible'),
        opacity,
        text: el.textContent || '',
        pointerEvents: cs.pointerEvents,
        rect: { left: r.left, top: r.top, right: r.right, bottom: r.bottom, width: r.width, height: r.height },
        vw: window.innerWidth,
        vh: window.innerHeight,
      };
    })()`);

    const centerOf = (sel) => evalJs(`(() => {
      const el = document.querySelector(${JSON.stringify(sel)});
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2), left: r.left, top: r.top, right: r.right, bottom: r.bottom, width: r.width, height: r.height };
    })()`);

    const waitTipShown = (timeoutMs = 1100) =>
      waitForCond(`(() => { const el = document.querySelector('.app-tooltip.visible'); return !!el && getComputedStyle(el).visibility !== 'hidden' && parseFloat(getComputedStyle(el).opacity) > 0.5; })()`, timeoutMs, 30);

    const zoomInPt = await centerOf('[data-tool="zoom-in"]');
    const zoomOutPt = await centerOf('[data-tool="zoom-out"]');
    const modeHandPt = await centerOf('[data-tool="mode-hand"]');
    const undoPt = await centerOf('[data-tool="qat-undo"]');
    const closePt = await centerOf('[data-tool="win-close"]');
    const statusRightPt = await centerOf('.status-bar button[title="Properties Pane"]');
    assert(zoomInPt && zoomOutPt && modeHandPt && undoPt && closePt && statusRightPt, "Suite 34: required UI buttons missing");

    // 1. Rest on ribbon button: hidden before 600ms, visible with exact text by 1000ms
    await mouseMove(5, 5);
    const tRest = Date.now();
    await mouseMove(zoomInPt.x, zoomInPt.y);
    const waitBefore600 = Math.max(0, 500 - (Date.now() - tRest));
    if (waitBefore600 > 0) await sleep(waitBefore600);
    const tipEarly = await getTip();
    assert(!tipEarly.visible && !tipEarly.hasVisibleClass, `Suite 34: tooltip appeared too early (${Date.now() - tRest}ms): ${JSON.stringify(tipEarly)}`);
    assert(await waitTipShown(Math.max(450, 1050 - (Date.now() - tRest))), "Suite 34: tooltip did not appear within 1000ms on zoom-in");
    const tipZoomIn = await getTip();
    assert(
      tipZoomIn.text === "Zoom In" &&
        tipZoomIn.pointerEvents === "none" &&
        tipZoomIn.rect.top >= zoomInPt.bottom &&
        !new RegExp(viRe).test(tipZoomIn.text),
      `Suite 34: zoom-in tooltip mismatch: ${JSON.stringify(tipZoomIn)}`
    );

    // Leave button -> native title attribute must still be intact
    await mouseMove(5, 5);
    assert(
      (await evalJs(`document.querySelector('[data-tool="zoom-in"]')?.getAttribute('title')`)) === "Zoom In",
      "Suite 34: zoom-in title was not restored after leaving"
    );

    // 2. Move back and forth > 3px on button for 1.5s: must NOT appear
    const jitterStart = Date.now();
    let step = 0;
    while (Date.now() - jitterStart < 1520) {
      const dx = step % 2 === 0 ? -4 : 4;
      await mouseMove(zoomInPt.x + dx, zoomInPt.y);
      step += 1;
      await sleep(160);
      const tCur = await getTip();
      assert(!tCur.visible && !tCur.hasVisibleClass, `Suite 34: tooltip appeared while moving >3px at step ${step}`);
    }

    // 3. While visible, move to another button: hides immediately, new one stays hidden before 600ms, then appears
    assert(await waitTipShown(1100), "Suite 34: tooltip did not appear after jitter stopped");
    const tSwitch = Date.now();
    await mouseMove(zoomOutPt.x, zoomOutPt.y);
    const tipSwitchedNow = await getTip();
    assert(!tipSwitchedNow.visible && !tipSwitchedNow.hasVisibleClass, `Suite 34: old tooltip did not hide immediately on switch: ${JSON.stringify(tipSwitchedNow)}`);
    const waitSwitchBefore600 = Math.max(0, 500 - (Date.now() - tSwitch));
    if (waitSwitchBefore600 > 0) await sleep(waitSwitchBefore600);
    const tipSwitchEarly = await getTip();
    assert(!tipSwitchEarly.visible && !tipSwitchEarly.hasVisibleClass, `Suite 34: new tooltip appeared before 600ms after switch (${Date.now() - tSwitch}ms)`);
    assert(await waitTipShown(Math.max(450, 1050 - (Date.now() - tSwitch))), "Suite 34: zoom-out tooltip did not appear after switch");
    assert((await getTip()).text === "Zoom Out", `Suite 34: zoom-out tooltip text mismatch: ${(await getTip()).text}`);

    // 4. While visible, click -> hides immediately and stays hidden for 1s; leaving and returning shows it again
    await mouseDown(zoomOutPt.x, zoomOutPt.y);
    await mouseUp(zoomOutPt.x, zoomOutPt.y);
    const tipAfterClick = await getTip();
    assert(!tipAfterClick.visible && !tipAfterClick.hasVisibleClass, "Suite 34: tooltip did not hide immediately on click");
    await sleep(1050);
    const tipAfter1s = await getTip();
    assert(!tipAfter1s.visible && !tipAfter1s.hasVisibleClass, "Suite 34: tooltip re-appeared after click without leaving");
    await mouseMove(5, 5);
    await mouseMove(zoomOutPt.x, zoomOutPt.y);
    assert(await waitTipShown(1100), "Suite 34: tooltip did not re-appear after leaving and returning");

    // 5. Scroll (wheel) and keydown hide immediately
    await mouseWheel(zoomOutPt.x, zoomOutPt.y, 120);
    assert(
      await waitForCond(`!document.querySelector('.app-tooltip.visible')`, 400, 20),
      `Suite 34: tooltip did not hide on wheel/scroll: ${JSON.stringify(await getTip())}`
    );
    await mouseMove(modeHandPt.x, modeHandPt.y);
    assert(await waitTipShown(1100), "Suite 34: mode-hand tooltip did not appear");
    assert((await getTip()).text === "Drag to pan pages (H or hold Space)", `Suite 34: mode-hand text mismatch: ${(await getTip()).text}`);
    await keyPress("Escape", "Escape");
    const tipAfterKey = await getTip();
    assert(!tipAfterKey.visible && !tipAfterKey.hasVisibleClass, "Suite 34: tooltip did not hide on keydown");

    // 6. Disabled button with title shows tooltip (hit disabled button surface directly, not just inner SVG)
    assert(await evalJs(`document.querySelector('[data-tool="qat-undo"]')?.disabled === true`), "Suite 34: qat-undo expected to be disabled");
    await mouseMove(Math.round(undoPt.left + 3), Math.round(undoPt.top + 3));
    assert(await waitTipShown(1100), "Suite 34: disabled button (qat-undo) tooltip did not appear");
    const tipDisabled = await getTip();
    assert(tipDisabled.text === "Undo", `Suite 34: disabled qat-undo tooltip mismatch: ${JSON.stringify(tipDisabled)}`);
    await mouseMove(5, 5);
    assert(
      (await evalJs(`document.querySelector('[data-tool="qat-undo"]')?.getAttribute('title')`)) === "Undo",
      "Suite 34: disabled qat-undo title was not restored after leaving"
    );

    // 7. Live language switch while hovering updates tooltip text and restores updated title on leave
    await mouseMove(zoomInPt.x, zoomInPt.y);
    assert(await waitTipShown(1100), "Suite 34: zoom-in tooltip did not appear before lang switch");
    await evalJs(`document.querySelector('[data-tool="toggle-lang"]')?.click()`);
    assert(
      await waitForCond(`document.querySelector('.app-tooltip.visible')?.textContent === 'Phóng to'`, 800, 30),
      `Suite 34: tooltip did not update live on EN->VI switch, got: ${JSON.stringify(await getTip())}`
    );
    await mouseMove(5, 5);
    assert(
      (await evalJs(`document.querySelector('[data-tool="zoom-in"]')?.getAttribute('title')`)) === "Phóng to",
      "Suite 34: zoom-in title did not preserve updated Vietnamese value after leaving"
    );
    await evalJs(`document.querySelector('[data-tool="toggle-lang"]')?.click()`);
    assert(
      await waitForCond(`document.querySelector('[data-tool="zoom-in"]')?.getAttribute('title') === 'Zoom In'`, 800, 30),
      "Suite 34: language did not switch back to EN"
    );

    // 8. Viewport bounds at right edge (win-close) and bottom edge (status bar) + inert suppression + zero VI leak
    await mouseMove(closePt.x, closePt.y);
    assert(await waitTipShown(1100), "Suite 34: right-edge win-close tooltip did not appear");
    const tipClose = await getTip();
    assert(
      tipClose.text === "Close" &&
        tipClose.rect.left >= 0 &&
        tipClose.rect.right <= tipClose.vw &&
        tipClose.rect.top >= 0 &&
        tipClose.rect.bottom <= tipClose.vh,
      `Suite 34: right-edge tooltip out of viewport: ${JSON.stringify(tipClose)}`
    );

    await mouseMove(statusRightPt.x, statusRightPt.y);
    assert(await waitTipShown(1100), "Suite 34: bottom status-bar tooltip did not appear");
    const tipStatus = await getTip();
    assert(
      tipStatus.text === "Properties Pane" &&
        tipStatus.rect.left >= 0 &&
        tipStatus.rect.right <= tipStatus.vw &&
        tipStatus.rect.top >= 0 &&
        tipStatus.rect.bottom <= tipStatus.vh &&
        tipStatus.rect.bottom <= statusRightPt.top,
      `Suite 34: bottom status-bar tooltip out of viewport or not above button: ${JSON.stringify(tipStatus)}`
    );
    assert(!(await evalJs(`new RegExp("${viRe}").test(document.body.innerText)`)), "Suite 34: VI leak in EN tooltip mode");

    // Inert .app-shell hides visible tooltip immediately
    await evalJs(`document.querySelector('.app-shell').inert = true`);
    assert(
      await waitForCond(`!document.querySelector('.app-tooltip.visible')`, 400, 30),
      "Suite 34: tooltip did not hide when .app-shell became inert"
    );
    await evalJs(`document.querySelector('.app-shell').inert = false`);
    await mouseMove(5, 5);

    // 9. Click replaces the clicked element with a fresh DOM node at the same rect:
    // tooltip must stay suppressed until pointer leaves the clicked rect, then work again on re-entry.
    const rerenderPt = await evalJs(`(() => {
      const host = document.createElement('div');
      host.setAttribute('data-tool', 'e2e-tooltip-rerender-host');
      host.style.cssText = 'position:fixed;left:420px;top:180px;width:120px;height:32px;z-index:9000;';
      const makeBtn = (label, next) => {
        const b = document.createElement('button');
        b.type = 'button';
        b.setAttribute('data-tool', 'e2e-tooltip-rerender-btn');
        b.title = label;
        b.textContent = label;
        b.style.cssText = 'width:100%;height:100%;';
        if (next) {
          b.addEventListener('click', () => {
            b.remove();
            host.appendChild(makeBtn(next, null));
          });
        }
        return b;
      };
      host.appendChild(makeBtn('Action Before', 'Action After'));
      document.body.appendChild(host);
      const r = host.getBoundingClientRect();
      return { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) };
    })()`);
    try {
      await mouseMove(rerenderPt.x, rerenderPt.y);
      assert(await waitTipShown(1100), "Suite 34 (9): initial tooltip did not appear on rerender target");
      assert((await getTip()).text === "Action Before", `Suite 34 (9): unexpected initial tooltip text: ${(await getTip()).text}`);
      await mouseDown(rerenderPt.x, rerenderPt.y);
      await mouseUp(rerenderPt.x, rerenderPt.y);
      assert(
        await evalJs(`document.querySelector('[data-tool="e2e-tooltip-rerender-btn"]')?.textContent === 'Action After'`),
        "Suite 34 (9): clicked button was not replaced by a new element"
      );
      const tipRightAfterReplace = await getTip();
      assert(!tipRightAfterReplace.visible && !tipRightAfterReplace.hasVisibleClass, "Suite 34 (9): tooltip did not hide on click+replace");
      // Slight pointer jitter inside the same clicked rect triggers pointerover/pointermove on the replacement node
      await mouseMove(rerenderPt.x + 2, rerenderPt.y);
      await sleep(1050);
      const tipAfterReplace1s = await getTip();
      assert(
        !tipAfterReplace1s.visible && !tipAfterReplace1s.hasVisibleClass,
        `Suite 34 (9): tooltip re-appeared after click when element was replaced in place: ${JSON.stringify(tipAfterReplace1s)}`
      );
      // Leaving the clicked rect and returning must allow the replacement node's tooltip to appear
      await mouseMove(5, 5);
      await mouseMove(rerenderPt.x, rerenderPt.y);
      assert(await waitTipShown(1100), "Suite 34 (9): tooltip did not appear on replacement node after leaving and returning");
      assert((await getTip()).text === "Action After", `Suite 34 (9): replacement tooltip text mismatch: ${(await getTip()).text}`);
    } finally {
      await evalJs(`document.querySelector('[data-tool="e2e-tooltip-rerender-host"]')?.remove()`);
      await mouseMove(5, 5);
    }
    console.log(`SUITE 34 PASS: Unified Delayed Tooltips (${((Date.now() - s34Start) / 1000).toFixed(1)}s)`);

    }
    if (await startPart("35-35")) {
    // =========================================================================
    // SUITE 35: All UI Notifications & Page-Op Errors (1360x860 & 960x620, VI & EN)
    // =========================================================================
    const s35Start = Date.now();
    await evalJs(`window.__NEXT_PICK_PDF__ = "C:\\\\Temp\\\\Sample_A.pdf";`);

    const s35MeasureEl = async (selector) => {
      return await evalJs(`(() => {
        const el = document.querySelector(${JSON.stringify(selector)});
        if (!el) return null;
        const r = el.getBoundingClientRect();
        const cs = getComputedStyle(el);
        const text = (el.textContent || "").trim();
        const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
        const wordLines = [];
        let node;
        while ((node = walker.nextNode())) {
          const s = node.nodeValue || "";
          const re = /\\S+/g;
          let m;
          while ((m = re.exec(s)) !== null) {
            const rg = document.createRange();
            rg.setStart(node, m.index);
            rg.setEnd(node, m.index + m[0].length);
            const rects = Array.from(rg.getClientRects()).filter(x => x.width > 0 && x.height > 0);
            if (!rects.length) continue;
            const top = rects[0].top;
            let line = wordLines.find(l => Math.abs(l.top - top) < 4);
            if (!line) { line = { top, words: [] }; wordLines.push(line); }
            line.words.push(m[0]);
          }
        }
        wordLines.sort((a, b) => a.top - b.top);
        const lineCount = wordLines.length;
        const lastLineWords = lineCount > 0 ? wordLines[lineCount - 1].words.length : 0;
        return {
          text,
          lineCount,
          lastLineWords,
          orphan: lineCount > 1 && lastLineWords === 1,
          overflowX: el.scrollWidth > el.clientWidth + 1,
          outOfViewport: r.left < -0.5 || r.top < -0.5 || r.right > window.innerWidth + 0.5 || r.bottom > window.innerHeight + 0.5,
          textAlign: cs.textAlign,
          linesText: wordLines.map(l => l.words.join(" "))
        };
      })()`);
    };

    const s35WaitToast = async (expectedText, ms = 1400) => {
      const end = Date.now() + ms;
      let last = null;
      while (Date.now() < end) {
        const m = await s35MeasureEl(".toast");
        if (m && m.text) {
          last = m;
          if (!expectedText || m.text === expectedText) return m;
        }
        await sleep(25);
      }
      return last;
    };

    const s35SetInput = async (selector, val) => {
      await evalJs(`(() => {
        const el = document.querySelector(${JSON.stringify(selector)});
        if (!el) throw new Error('Suite 35 missing input ' + ${JSON.stringify(selector)});
        const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
        Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, ${JSON.stringify(val)});
        el.dispatchEvent(new Event('input', { bubbles: true }));
      })()`);
    };

    const s35VisStage = async () => {
      return await evalJs(`(() => {
        const vp = document.querySelector('.canvas-viewport').getBoundingClientRect();
        const r = document.querySelector('.page-stage').getBoundingClientRect();
        const top = Math.max(vp.top + 20, r.top + 20);
        const bot = Math.min(vp.bottom - 20, r.bottom - 20);
        const left = Math.max(vp.left + 10, r.left + 10);
        const right = Math.min(vp.right - 10, r.right - 10);
        return { left, top, w: Math.max(40, right - left), h: Math.max(40, bot - top) };
      })()`);
    };

    const s35Expected = {
      vi: {
        toastImageInserted: "Đã chèn ảnh vào trang.",
        toastRectInserted: "Đã thêm hình chữ nhật.",
        toastShapeInserted: "Đã chèn hình vector.",
        toastObjectDeleted: "Đã xóa đối tượng.",
        toastDuplicated: "Đã nhân bản đối tượng.",
        toastImageReplaced: "Đã thay ảnh trong khung.",
        toastFormUngrouped: "Đã tách nhóm đối tượng rời.",
        toastJoinedText: "Đã gộp các đoạn văn bản.",
        toastSplitText: "Đã tách khối văn bản.",
        toastTextReplaced: "Đã cập nhật văn bản.",
        toastTextAdded: "Đã thêm văn bản mới.",
        toastParagraphUpdated: "Đã cập nhật và dàn lại đoạn văn bản.",
        toastShapeTextUpdated: "Đã cập nhật chữ trong hình.",
        toastCropped: "Đã cắt xén trang.",
        toastAnnotAdded: "Đã thêm chú thích vào trang.",
        toastAnnotDeleted: "Đã xóa chú thích.",
        toastFlattened: "Đã gộp phẳng chú thích vào nội dung trang.",
        toastRedacted: "Đã xóa mật vĩnh viễn các vùng đã chọn.",
        toastExtractedTab: "Đã trích xuất 1\u00A0trang sang thẻ mới.",
        toastMergedTabsIn1: "Đã gộp 1\u00A0thẻ vào cửa sổ này.",
        toastMergedTabsIn2: "Đã gộp 2\u00A0thẻ vào cửa sổ này.",
        toastPasswordSet: "Đã đặt mật khẩu bảo vệ.",
        toastPasswordRemoved: "Đã gỡ mật khẩu bảo vệ.",
        securityPwMismatch: "Mật khẩu nhập lại không khớp.",
        securityPwEmpty: "Chưa nhập mật khẩu.",
        measureCalibratePrefix: "Đã hiệu chuẩn: ",
        errUndo: "Không hoàn tác được.",
        errRedo: "Không làm lại được.",
        errRotate: "Không xoay được trang.",
        errAutoRotate: "Không tự xoay được trang.",
        errInsertImage: "Không chèn được ảnh.",
        errInsertRect: "Không vẽ được hình.",
        errDeleteObj: "Không xóa được đối tượng.",
        errReorderZ: "Không đổi được thứ tự lớp.",
        errTransformObj: "Không thay đổi được đối tượng.",
        errStyleObj: "Không đổi được kiểu đối tượng.",
        errReplaceText: "Không sửa được văn bản.",
        errAddText: "Không thêm được văn bản.",
        errCrop: "Không cắt xén được trang.",
        errAnnot: "Không cập nhật được chú thích.",
        errRedactNested: "Không xóa mật được trang\u00A01. Rã nhóm đối tượng rồi thử lại.",
        errPassword: "Không đổi được mật khẩu.",
        errMeta: "Không cập nhật được thông tin tệp.",
        errInsertFiles: "Không chèn được tệp.",
        errExtract: "Không trích xuất được trang.",
        errOrganize: "Không sắp xếp được trang.",
        errMergeTabs: "Không gộp được thẻ sang cửa sổ kia.",
        errScanClean: "Không làm sạch được trang scan.",
        errScanCleanDetect: "Không kiểm tra được trang scan.",
        errScanCleanPreview: "Không tạo được ảnh xem trước.",
        scanCleanSkippedPhoto: "Bỏ qua trang\u00A02 vì là trang ảnh.",
        scanCleanStraightenSkipped: "Không nắn thẳng trang\u00A01 vì có chữ hoặc ghi chú.",
      },
      en: {
        toastImageInserted: "Image inserted.",
        toastRectInserted: "Rectangle added.",
        toastShapeInserted: "Vector shape inserted.",
        toastObjectDeleted: "Object deleted.",
        toastDuplicated: "Duplicated selected object(s).",
        toastImageReplaced: "Image replaced in-place.",
        toastFormUngrouped: "Form XObject ungrouped into objects.",
        toastJoinedText: "Text blocks joined.",
        toastSplitText: "Text block split.",
        toastTextReplaced: "Text updated.",
        toastTextAdded: "Text added.",
        toastParagraphUpdated: "Paragraph updated and reflowed.",
        toastShapeTextUpdated: "Updated shape text.",
        toastCropped: "Page(s) cropped.",
        toastAnnotAdded: "Annotation added.",
        toastAnnotDeleted: "Annotation deleted.",
        toastFlattened: "Annotations flattened into page content.",
        toastRedacted: "Redactions permanently applied.",
        toastExtractedTab: "Extracted 1 page(s) into a new unsaved tab.",
        toastMergedTabsIn1: "Merged 1 tab into this window.",
        toastMergedTabsIn2: "Merged 2 tabs into this window.",
        toastPasswordSet: "Password protection applied.",
        toastPasswordRemoved: "Password protection removed.",
        securityPwMismatch: "Passwords do not match.",
        securityPwEmpty: "No password entered.",
        measureCalibratePrefix: "Calibrated: ",
        errUndo: "Could not undo.",
        errRedo: "Could not redo.",
        errRotate: "Could not rotate page.",
        errAutoRotate: "Could not auto-rotate pages.",
        errInsertImage: "Could not insert image.",
        errInsertRect: "Could not draw shape.",
        errDeleteObj: "Could not delete object.",
        errReorderZ: "Could not reorder layer.",
        errTransformObj: "Could not transform object.",
        errStyleObj: "Could not update object style.",
        errReplaceText: "Could not edit text.",
        errAddText: "Could not add text.",
        errCrop: "Could not crop page.",
        errAnnot: "Could not update annotation.",
        errRedactNested: "Could not redact page\u00A01. Ungroup the object and try again.",
        errPassword: "Could not update password.",
        errMeta: "Could not update document info.",
        errInsertFiles: "Could not insert file.",
        errExtract: "Could not extract pages.",
        errOrganize: "Could not organize pages.",
        errMergeTabs: "Could not merge tabs.",
        errScanClean: "Could not clean scanned pages.",
        errScanCleanDetect: "Could not detect scanned pages.",
        errScanCleanPreview: "Could not render preview.",
        scanCleanSkippedPhoto: "Skipped page 2 because it is a photo.",
        scanCleanStraightenSkipped: "Page 1 is not straightened because it has text or annotations.",
      },
    };

    let s35Checked = 0;
    const s35AssertNotice = (label, lang, vp, m, expectedText, { prefix = null, maxLines = 1, requireCenter = true } = {}) => {
      s35Checked += 1;
      assert(m, `Suite 35 [${lang} ${vp}] ${label}: notice element missing`);
      if (expectedText) {
        assert(m.text === expectedText, `Suite 35 [${lang} ${vp}] ${label}: text mismatch got=${JSON.stringify(m.text)} exp=${JSON.stringify(expectedText)}`);
      }
      if (prefix) {
        assert(m.text.startsWith(prefix) && m.text.endsWith(" mm/pt"), `Suite 35 [${lang} ${vp}] ${label}: unexpected calibrated text ${JSON.stringify(m.text)}`);
      }
      assert(!m.overflowX && !m.outOfViewport, `Suite 35 [${lang} ${vp}] ${label}: clipped or out of viewport: ${JSON.stringify(m)}`);
      assert(!m.orphan, `Suite 35 [${lang} ${vp}] ${label}: orphan last word: ${JSON.stringify(m.linesText)}`);
      assert(m.lineCount >= 1 && m.lineCount <= maxLines, `Suite 35 [${lang} ${vp}] ${label}: expected <=${maxLines} line(s), got ${m.lineCount}: ${JSON.stringify(m.linesText)}`);
      if (requireCenter) {
        assert(m.textAlign === "center", `Suite 35 [${lang} ${vp}] ${label}: expected centered toast, got textAlign=${m.textAlign}`);
      }
    };

    for (const [lang, w, h] of [["vi", 1360, 860], ["vi", 960, 620], ["en", 1360, 860], ["en", 960, 620]]) {
      const vp = `${w}x${h}`;
      const exp = s35Expected[lang];
      await send("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 1, mobile: false });
      await sleep(80);
      await evalJs(`window.__E2E_EXTRA_OBJS__ = true`);
      await evalJs(`document.querySelector('[data-tool="qat-new"]').click()`);
      await sleep(180);
      await evalJs(`(() => { window.__E2E_EXTRA_OBJS__ = false; const vp = document.querySelector('.canvas-viewport'); if (vp) vp.scrollTop = 0; })()`);
      if ((await evalJs(`document.documentElement.lang`)) !== lang) {
        await evalJs(`document.querySelector('[data-tool="toggle-lang"]').click()`);
        await sleep(100);
      }

      const fireToast = async (label, expectedText, fn, opts = {}) => {
        await fn();
        const m = await s35WaitToast(expectedText);
        s35AssertNotice(label, lang, vp, m, expectedText, opts);
      };

      await openRightPanel();
      // Edit tab toasts
      await evalJs(`document.querySelector('[data-ribbon-tab="edit"]').click()`);
      await sleep(60);
      await fireToast("toastImageInserted", exp.toastImageInserted, async () => {
        await evalJs(`document.querySelector('[data-tool="insert-image"]').click()`);
      });
      await fireToast("toastRectInserted", exp.toastRectInserted, async () => {
        await evalJs(`document.querySelector('[data-tool="insert-rect"]').click()`);
      });
      await fireToast("toastShapeInserted", exp.toastShapeInserted, async () => {
        await evalJs(`document.querySelector('[data-tool="insert-ellipse"]').click()`);
      });
      await fireToast("toastDuplicated", exp.toastDuplicated, async () => {
        assert(await waitForCond(`document.querySelectorAll('.obj-box.selected').length >= 1`, 1500, 25), `Suite 35 [${lang} ${vp}]: inserted shape not selected before Ctrl+D`);
        await keyPress("d", "KeyD", 2);
      });
      await fireToast("toastObjectDeleted", exp.toastObjectDeleted, async () => {
        assert(await waitForCond(`document.querySelectorAll('.obj-box.selected').length >= 1`, 1500, 25), `Suite 35 [${lang} ${vp}]: duplicated shape not selected before delete`);
        await evalJs(`document.querySelector('[data-tool="delete-obj"]').click()`);
      });
      await fireToast("toastImageReplaced", exp.toastImageReplaced, async () => {
        assert(await waitForCond(`!!document.querySelector('.obj-box.type-image')`, 1500, 25), `Suite 35 [${lang} ${vp}]: missing image obj-box`);
        await evalJs(`document.querySelector('.obj-box.type-image')?.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))`);
        await evalJs(`document.querySelector('.obj-box.type-image')?.dispatchEvent(new MouseEvent('mouseup', { bubbles: true }))`);
        assert(await waitForCond(`!!document.querySelector('[data-tool="replace-image-btn"]')`, 1500, 25), `Suite 35 [${lang} ${vp}]: missing replace-image-btn`);
        await evalJs(`document.querySelector('[data-tool="replace-image-btn"]')?.click()`);
      });
      await fireToast("toastFormUngrouped", exp.toastFormUngrouped, async () => {
        assert(await waitForCond(`!!document.querySelector('.obj-box.type-form')`, 1500, 25), `Suite 35 [${lang} ${vp}]: missing form obj-box`);
        await evalJs(`document.querySelector('.obj-box.type-form')?.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))`);
        await evalJs(`document.querySelector('.obj-box.type-form')?.dispatchEvent(new MouseEvent('mouseup', { bubbles: true }))`);
        assert(await waitForCond(`!!document.querySelector('[data-tool="ungroup-form-btn"]')`, 1500, 25), `Suite 35 [${lang} ${vp}]: missing ungroup-form-btn`);
        await evalJs(`document.querySelector('[data-tool="ungroup-form-btn"]')?.click()`);
      });
      await fireToast("toastShapeTextUpdated", exp.toastShapeTextUpdated, async () => {
        assert(await waitForCond(`!!document.querySelector('.obj-box.type-path')`, 1500, 25), `Suite 35 [${lang} ${vp}]: missing path obj-box`);
        await evalJs(`document.querySelector('.obj-box.type-path')?.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))`);
        await evalJs(`document.querySelector('.obj-box.type-path')?.dispatchEvent(new MouseEvent('mouseup', { bubbles: true }))`);
        assert(await waitForCond(`!!document.querySelector('[data-tool="shape-text-input"]')`, 1500, 25), `Suite 35 [${lang} ${vp}]: missing shape-text-input`);
        await s35SetInput('[data-tool="shape-text-input"]', "Box Label");
        await sleep(30);
        await evalJs(`document.querySelector('[data-tool="shape-text-apply"]')?.click()`);
      });
      await fireToast("toastTextReplaced", exp.toastTextReplaced, async () => {
        await evalJs(`document.querySelector('[data-tool="edit-text"]').click()`);
        await sleep(90);
        await evalJs(`document.querySelector('.obj-box.type-text')?.click()`);
        await sleep(90);
        await evalJs(`(() => {
          const ed = document.querySelector('.inline-on-page-editor [contenteditable]');
          if (ed) { ed.textContent = 'Updated Text'; ed.dispatchEvent(new Event('input', { bubbles: true })); }
          const ta = document.querySelector('.inline-on-page-editor textarea, .floating-text-editor textarea');
          if (ta) { Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(ta, 'Updated Text'); ta.dispatchEvent(new Event('input', { bubbles: true })); }
          document.querySelector('.inline-on-page-editor .primary-btn, .floating-text-editor .primary-btn')?.click();
        })()`);
      });
      await fireToast("toastTextAdded", exp.toastTextAdded, async () => {
        await evalJs(`document.querySelector('[data-tool="add-text"]').click()`);
        await sleep(70);
        const pt = await s35VisStage();
        await mouseDown(pt.left + pt.w * 0.35, pt.top + pt.h * 0.35);
        await mouseUp(pt.left + pt.w * 0.35, pt.top + pt.h * 0.35);
        await sleep(90);
        await evalJs(`(() => {
          const ed = document.querySelector('.inline-on-page-editor [contenteditable]');
          if (ed) { ed.textContent = 'New Text'; ed.dispatchEvent(new Event('input', { bubbles: true })); }
          const ta = document.querySelector('.inline-on-page-editor textarea, .floating-text-editor textarea');
          if (ta) { Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(ta, 'New Text'); ta.dispatchEvent(new Event('input', { bubbles: true })); }
          document.querySelector('.inline-on-page-editor .primary-btn, .floating-text-editor .primary-btn')?.click();
        })()`);
      });
      await fireToast("toastParagraphUpdated", exp.toastParagraphUpdated, async () => {
        await evalJs(`window.__E2E_TWO_PARAS__ = false`);
        await evalJs(`document.querySelector('[data-tool="edit-paragraph"]').click()`);
        await sleep(110);
        await evalJs(`document.querySelector('.para-box')?.click()`);
        await sleep(110);
        await evalJs(`(() => {
          const ta = document.querySelector('.inline-on-page-editor textarea');
          Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(ta, ta.value + ' X');
          ta.dispatchEvent(new Event('input', { bubbles: true }));
        })()`);
        await sleep(60);
        await evalJs(`document.querySelector('.inline-on-page-editor .primary-btn, .floating-text-editor .primary-btn')?.click()`);
      });
      await fireToast("toastSplitText", exp.toastSplitText, async () => {
        await evalJs(`document.querySelector('.para-box')?.click()`);
        await sleep(110);
        await evalJs(`(() => {
          document.querySelector('.inline-on-page-editor textarea').setSelectionRange(5, 5);
        })()`);
        await sleep(40);
        await evalJs(`document.querySelector('[data-tool="split-textbox-btn"]')?.click()`);
      });
      await fireToast("toastJoinedText", exp.toastJoinedText, async () => {
        await evalJs(`window.__E2E_TWO_PARAS__ = true`);
        await evalJs(`document.querySelector('[data-tool="mode-view"]').click()`);
        await sleep(40);
        await evalJs(`document.querySelector('[data-tool="edit-paragraph"]').click()`);
        await sleep(120);
        const pts = await evalJs(`Array.from(document.querySelectorAll('.para-box')).map(el => { const r = el.getBoundingClientRect(); return { x: r.left + 15, y: r.top + 10 }; })`);
        assert(pts.length >= 2, `Suite 35 [${lang} ${vp}]: expected >=2 para-box for join`);
        await mouseDown(pts[0].x, pts[0].y, "left", 1, 1, 8);
        await mouseUp(pts[0].x, pts[0].y, "left", 0, 1, 8);
        await sleep(40);
        await mouseDown(pts[1].x, pts[1].y, "left", 1, 1, 8);
        await mouseUp(pts[1].x, pts[1].y, "left", 0, 1, 8);
        await sleep(60);
        await evalJs(`document.querySelector('[data-tool="join-textboxes-btn"]')?.click()`);
        await evalJs(`window.__E2E_TWO_PARAS__ = false`);
      });

      // Crop
      await evalJs(`document.querySelector('[data-ribbon-tab="page"]').click()`);
      await sleep(60);
      await fireToast("toastCropped", exp.toastCropped, async () => {
        await evalJs(`document.querySelector('[data-tool="mode-crop"]').click()`);
        await sleep(90);
        await evalJs(`document.querySelector('.sidebar-right .primary-btn')?.click()`);
      });

      // Comment tab: annot add/delete/flatten + measure calibrate
      await evalJs(`document.querySelector('[data-ribbon-tab="review"]').click()`);
      await sleep(60);
      await fireToast("toastAnnotAdded", exp.toastAnnotAdded, async () => {
        await evalJs(`document.querySelector('[data-tool="annot-highlight"]').click()`);
        await sleep(70);
        const r = await s35VisStage();
        await mouseDown(r.left + r.w * 0.2, r.top + r.h * 0.35);
        await mouseMove(r.left + r.w * 0.45, r.top + r.h * 0.45, 1);
        await mouseUp(r.left + r.w * 0.45, r.top + r.h * 0.45);
      });
      await fireToast("toastAnnotDeleted", exp.toastAnnotDeleted, async () => {
        const pt = await evalJs(`(() => { const b = document.querySelector('.annot-box')?.getBoundingClientRect(); return b ? { x: b.left + b.width/2, y: b.top + b.height/2 } : null; })()`);
        assert(pt, `Suite 35 [${lang} ${vp}]: missing .annot-box`);
        await mouseDown(pt.x, pt.y);
        await mouseUp(pt.x, pt.y);
        await sleep(60);
        await keyPress("Delete", "Delete");
      });
      await fireToast("toastFlattened", exp.toastFlattened, async () => {
        await evalJs(`document.querySelector('[data-tool="annot-flatten"]').click()`);
      });
      await fireToast("measureCalibrateDone(toast)", null, async () => {
        await evalJs(`document.querySelector('[data-tool="measure-calibrate"]').click()`);
        await sleep(70);
        const r = await s35VisStage();
        await mouseDown(r.left + r.w * 0.2, r.top + r.h * 0.35);
        await mouseUp(r.left + r.w * 0.2, r.top + r.h * 0.35);
        await sleep(40);
        await mouseDown(r.left + r.w * 0.5, r.top + r.h * 0.35);
        await mouseUp(r.left + r.w * 0.5, r.top + r.h * 0.35);
        await sleep(100);
        await s35SetInput('.floating-text-editor input', "100");
        await sleep(40);
        await evalJs(`document.querySelector('.floating-text-editor .primary-btn')?.click()`);
      }, { prefix: exp.measureCalibratePrefix });
      await evalJs(`document.querySelector('[data-tool="measure-distance"]').click()`);
      await sleep(70);
      s35AssertNotice("measureCalibrateDone(pill)", lang, vp, await s35MeasureEl('.sidebar-right .inspector-stat-pill'), null, {
        prefix: exp.measureCalibratePrefix,
        requireCenter: false,
      });

      // Redact & errRedactNested
      await evalJs(`document.querySelector('[data-ribbon-tab="protect"]').click()`);
      await sleep(60);
      await fireToast("toastRedacted", exp.toastRedacted, async () => {
        await evalJs(`document.querySelector('[data-tool="mode-redact"]').click()`);
        await sleep(70);
        const r = await s35VisStage();
        await mouseDown(r.left + r.w * 0.2, r.top + r.h * 0.3);
        await mouseMove(r.left + r.w * 0.5, r.top + r.h * 0.5, 1);
        await mouseUp(r.left + r.w * 0.5, r.top + r.h * 0.5);
        await sleep(70);
        await evalJs(`document.querySelector('.sidebar-right .danger-btn')?.click()`);
      });
      await fireToast("errRedactNested", exp.errRedactNested, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'apply_redactions', error: 'REDACT_NESTED: page 1 has content inside a grouped object' }`);
        const r = await s35VisStage();
        await mouseDown(r.left + r.w * 0.2, r.top + r.h * 0.3);
        await mouseMove(r.left + r.w * 0.5, r.top + r.h * 0.5, 1);
        await mouseUp(r.left + r.w * 0.5, r.top + r.h * 0.5);
        await sleep(70);
        await evalJs(`document.querySelector('.sidebar-right .danger-btn')?.click()`);
      });
      await keyPress("Escape", "Escape");
      await sleep(40);

      // Extract tab + OrganizeStudio errors
      await evalJs(`document.querySelector('[data-ribbon-tab="page"]').click()`);
      await sleep(60);
      await fireToast("toastExtractedTab", exp.toastExtractedTab, async () => {
        await evalJs(`document.querySelector('[data-tool="organize"]').click()`);
        await sleep(140);
        await evalJs(`document.querySelector('.org-card')?.click()`);
        await sleep(40);
        await evalJs(`document.querySelector('[data-tool="org-extract"]')?.click()`);
      });
      await evalJs(`(() => { const c = document.querySelectorAll('.doc-tab-close'); if (c.length > 1) c[c.length - 1].click(); })()`);
      await sleep(60);
      await evalJs(`document.querySelector('[data-tool="confirm-discard"]')?.click()`);
      await sleep(60);

      // Merged tabs in (1 & 2)
      await fireToast("toastMergedTabsIn(1)", exp.toastMergedTabsIn1, async () => {
        await evalJs(`window.dispatchEvent(new CustomEvent('rustpdf:import-transferred-tabs', { detail: [{ doc: { doc_id: 's35-imp1-${lang}-${w}', file_name: 'Imp1.pdf', file_path: null, page_count: 1, pages: [{ index: 0, width_pt: 595.28, height_pt: 841.89, rotation: 0 }], dirty: false, can_undo: false, can_redo: false, revision: 1 }, current_page: 0, zoom: 1 }] }))`);
      });
      await evalJs(`document.querySelectorAll('.doc-tab-close')[document.querySelectorAll('.doc-tab-close').length - 1]?.click()`);
      await sleep(50);
      await fireToast("toastMergedTabsIn(2)", exp.toastMergedTabsIn2, async () => {
        await evalJs(`window.dispatchEvent(new CustomEvent('rustpdf:import-transferred-tabs', { detail: [
          { doc: { doc_id: 's35-imp2a-${lang}-${w}', file_name: 'Imp2a.pdf', file_path: null, page_count: 1, pages: [{ index: 0, width_pt: 595.28, height_pt: 841.89, rotation: 0 }], dirty: false, can_undo: false, can_redo: false, revision: 1 }, current_page: 0, zoom: 1 },
          { doc: { doc_id: 's35-imp2b-${lang}-${w}', file_name: 'Imp2b.pdf', file_path: null, page_count: 1, pages: [{ index: 0, width_pt: 595.28, height_pt: 841.89, rotation: 0 }], dirty: false, can_undo: false, can_redo: false, revision: 1 }, current_page: 0, zoom: 1 }
        ] }))`);
      });
      await evalJs(`document.querySelectorAll('.doc-tab-close')[document.querySelectorAll('.doc-tab-close').length - 1]?.click()`);
      await sleep(40);
      await evalJs(`document.querySelectorAll('.doc-tab-close')[document.querySelectorAll('.doc-tab-close').length - 1]?.click()`);
      await sleep(50);

      // Doc info modal: securityPwMismatch, toastPasswordSet, errPassword, toastPasswordRemoved, errMeta
      await evalJs(`document.querySelector('[data-ribbon-tab="home"]').click()`);
      await sleep(60);
      await evalJs(`window.__E2E_META_ENCRYPTED__ = false`);
      await evalJs(`document.querySelector('[data-ribbon-tab="protect"]').click()`);
      await sleep(60);
      await evalJs(`document.querySelector('[data-tool="protect-password"]').click()`);
      await sleep(120);
      await fireToast("securityPwMismatch", exp.securityPwMismatch, async () => {
        await evalJs(`(() => {
          const ins = document.querySelectorAll('.modal-body input[type="password"]');
          const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
          set.call(ins[0], 'abc123'); ins[0].dispatchEvent(new Event('input', { bubbles: true }));
          set.call(ins[1], 'xyz999'); ins[1].dispatchEvent(new Event('input', { bubbles: true }));
        })()`);
        await sleep(40);
        await evalJs(`document.querySelector('.modal-body .secondary-btn')?.click()`);
      });
      await fireToast("toastPasswordSet", exp.toastPasswordSet, async () => {
        await evalJs(`(() => {
          const ins = document.querySelectorAll('.modal-body input[type="password"]');
          const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
          set.call(ins[0], 'abc123'); ins[0].dispatchEvent(new Event('input', { bubbles: true }));
          set.call(ins[1], 'abc123'); ins[1].dispatchEvent(new Event('input', { bubbles: true }));
        })()`);
        await sleep(40);
        await evalJs(`document.querySelector('.modal-body .secondary-btn')?.click()`);
      });
      await fireToast("errPassword", exp.errPassword, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'set_doc_password', error: 'Sim' }`);
        await evalJs(`document.querySelector('.modal-body .danger-btn')?.click()`);
      });
      await fireToast("toastPasswordRemoved", exp.toastPasswordRemoved, async () => {
        await evalJs(`document.querySelector('.modal-body .danger-btn')?.click()`);
      });
      await fireToast("errMeta", exp.errMeta, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'set_doc_metadata', error: 'Sim' }`);
        await evalJs(`document.querySelector('.modal-foot .primary-btn')?.click()`);
      });
      await evalJs(`document.querySelector('.modal-foot .secondary-btn')?.click()`);
      await sleep(60);

      // Backstage Save As encrypted -> securityPwEmpty
      await evalJs(`document.querySelector('[data-tool="file-tab"]').click()`);
      await sleep(70);
      await evalJs(`document.querySelector('[data-tool="backstage-save-as"]').click()`);
      await sleep(70);
      await evalJs(`document.querySelector('[data-variant="encrypted"]').click()`);
      await sleep(50);
      await fireToast("securityPwEmpty", exp.securityPwEmpty, async () => {
        await evalJs(`document.querySelector('[data-tool="backstage-save-variant"]').click()`);
      });
      await evalJs(`document.querySelector('[data-tool="backstage-back"]').click()`);
      await sleep(70);

      // Page-operation err* toasts
      await evalJs(`document.querySelector('[data-tool="qat-undo"]')?.click()`);
      await sleep(90);
      await fireToast("errUndo", exp.errUndo, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'undo', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-tool="qat-undo"]')?.click()`);
      });
      await fireToast("errRedo", exp.errRedo, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'redo', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-tool="qat-redo"]')?.click()`);
      });
      await fireToast("errRotate", exp.errRotate, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'rotate_pages', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-ribbon-tab="page"]').click()`);
        await sleep(60);
        await evalJs(`document.querySelector('[data-tool="rotate-right"]')?.click()`);
      });
      await fireToast("errAutoRotate", exp.errAutoRotate, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'smart_auto_rotate', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-ribbon-tab="page"]').click()`);
        await sleep(60);
        await evalJs(`document.querySelector('[data-tool="auto-rotate"]')?.click()`);
      });
      await evalJs(`document.querySelector('[data-ribbon-tab="edit"]').click()`);
      await sleep(60);
      await fireToast("errInsertImage", exp.errInsertImage, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'insert_image_object', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-tool="insert-image"]')?.click()`);
      });
      await fireToast("errInsertRect", exp.errInsertRect, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'insert_rect_object', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-tool="insert-rect"]')?.click()`);
      });
      await fireToast("errDeleteObj", exp.errDeleteObj, async () => {
        await evalJs(`document.querySelector('[data-tool="edit-object"]').click()`);
        assert(await waitForCond(`!!document.querySelector('.obj-box.type-path')`, 1500, 25), `Suite 35 [${lang} ${vp}]: missing path obj-box for errDeleteObj`);
        await evalJs(`document.querySelector('.obj-box.type-path')?.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))`);
        await evalJs(`document.querySelector('.obj-box.type-path')?.dispatchEvent(new MouseEvent('mouseup', { bubbles: true }))`);
        assert(await waitForCond(`document.querySelectorAll('.obj-box.selected').length >= 1`, 1500, 25), `Suite 35 [${lang} ${vp}]: path not selected for errDeleteObj`);
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'delete_object', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-tool="delete-obj"]')?.click()`);
      });
      await fireToast("errReorderZ", exp.errReorderZ, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'reorder_object_z', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-tool="bring-front"]')?.click()`);
      });
      await fireToast("errTransformObj", exp.errTransformObj, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'duplicate_objects', error: 'Sim' }`);
        await keyPress("d", "KeyD", 2);
      });
      await fireToast("errStyleObj", exp.errStyleObj, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'set_object_style', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-tool="toggle-no-fill"]')?.click()`);
      });
      await fireToast("errReplaceText", exp.errReplaceText, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'set_shape_text', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-tool="shape-text-apply"]')?.click()`);
      });
      await fireToast("errAddText", exp.errAddText, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'add_text_object', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-tool="add-text"]').click()`);
        await sleep(70);
        const pt = await s35VisStage();
        await mouseDown(pt.left + pt.w * 0.35, pt.top + pt.h * 0.35);
        await mouseUp(pt.left + pt.w * 0.35, pt.top + pt.h * 0.35);
        await sleep(90);
        await evalJs(`(() => {
          const ed = document.querySelector('.inline-on-page-editor [contenteditable]');
          if (ed) { ed.textContent = 'ErrText'; ed.dispatchEvent(new Event('input', { bubbles: true })); }
          const ta = document.querySelector('.inline-on-page-editor textarea, .floating-text-editor textarea');
          if (ta) { Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(ta, 'ErrText'); ta.dispatchEvent(new Event('input', { bubbles: true })); }
          document.querySelector('.inline-on-page-editor .primary-btn, .floating-text-editor .primary-btn')?.click();
        })()`);
      });
      await evalJs(`document.querySelector('[data-ribbon-tab="page"]').click()`);
      await sleep(60);
      await fireToast("errCrop", exp.errCrop, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'crop_pages', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-tool="mode-crop"]').click()`);
        await sleep(70);
        await evalJs(`document.querySelector('.sidebar-right .primary-btn')?.click()`);
      });
      await evalJs(`document.querySelector('[data-tool="organize"]').click()`);
      await sleep(140);
      await evalJs(`document.querySelector('.org-card')?.click()`);
      await sleep(40);
      await fireToast("errInsertFiles", exp.errInsertFiles, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'open_pdf', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-tool="org-insert-files"]')?.click()`);
      });
      await fireToast("errExtract", exp.errExtract, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'extract_pages_to_doc', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-tool="org-extract"]')?.click()`);
      });
      await fireToast("errOrganize", exp.errOrganize, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'organize_pages', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-tool="org-rotate-right"]')?.click()`);
        await sleep(40);
        await evalJs(`document.querySelector('.modal-foot .primary-btn')?.click()`);
      });
      await keyPress("Escape", "Escape");
      await sleep(60);
      await evalJs(`document.querySelector('[data-ribbon-tab="review"]').click()`);
      await sleep(60);
      await fireToast("errAnnot", exp.errAnnot, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'flatten_page_annotations', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-tool="annot-flatten"]').click()`);
      });
      await fireToast("errMergeTabs", exp.errMergeTabs, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'transfer_tabs_to_peer_window', error: 'Sim' }`);
        await evalJs(`window.dispatchEvent(new CustomEvent('rustpdf:window-merge-all-request', { detail: { targetPipe: '\\\\\\\\.\\\\pipe\\\\TestPipe' } }))`);
      });

      // ScanClean new notices (Việc 2 & 3) + ScanClean error notices
      await evalJs(`document.querySelector('[data-ribbon-tab="home"]').click()`);
      await sleep(60);
      await evalJs(`document.querySelector('[data-tool="open-scan-clean"]').click()`);
      assert(await waitForCond(`!!document.querySelector('[data-tool="scanclean-straighten-skipped"]')`, 2500, 40), `Suite 35 [${lang} ${vp}]: scanclean-straighten-skipped did not render`);
      s35AssertNotice("scanCleanSkippedPhoto", lang, vp, await s35MeasureEl('[data-tool="scanclean-photo-skipped"]'), exp.scanCleanSkippedPhoto, { requireCenter: false });
      s35AssertNotice("scanCleanStraightenSkipped", lang, vp, await s35MeasureEl('[data-tool="scanclean-straighten-skipped"]'), exp.scanCleanStraightenSkipped, {
        maxLines: lang === "en" ? 2 : 1,
        requireCenter: false,
      });
      await fireToast("errScanClean", exp.errScanClean, async () => {
        await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'clean_scanned_pages', error: 'Sim' }`);
        await evalJs(`document.querySelector('[data-tool="scanclean-apply"]')?.click()`);
      });
      assert(await waitForCond(`!document.querySelector('[data-tool="scanclean-apply"]')?.disabled`, 1500, 25), `Suite 35 [${lang} ${vp}]: scanclean-apply stayed disabled after errScanClean`);
      await evalJs(`document.querySelector('.scanclean-card .modal-head .icon-btn')?.click()`);
      assert(await waitForCond(`!document.querySelector('.scanclean-card')`, 1500, 25), `Suite 35 [${lang} ${vp}]: ScanCleanModal did not close after errScanClean`);

      await evalJs(`window.__E2E_FAIL_ALWAYS__ = { cmd: 'detect_scanned_pages', error: 'Sim' }`);
      await evalJs(`document.querySelector('[data-tool="open-scan-clean"]').click()`);
      assert(await waitForCond(`!!document.querySelector('.scanclean-error')`, 1500, 25), `Suite 35 [${lang} ${vp}]: errScanCleanDetect did not render`);
      s35AssertNotice("errScanCleanDetect", lang, vp, await s35MeasureEl('.scanclean-error'), exp.errScanCleanDetect, { requireCenter: false });
      await evalJs(`window.__E2E_FAIL_ALWAYS__ = null`);
      await evalJs(`document.querySelector('.scanclean-card .modal-head .icon-btn')?.click()`);
      assert(await waitForCond(`!document.querySelector('.scanclean-card')`, 1500, 25), `Suite 35 [${lang} ${vp}]: ScanCleanModal did not close after errScanCleanDetect`);

      await evalJs(`window.__E2E_FAIL_ALWAYS__ = { cmd: 'preview_scan_clean', error: 'Sim' }`);
      await evalJs(`document.querySelector('[data-tool="open-scan-clean"]').click()`);
      assert(await waitForCond(`!!document.querySelector('.scanclean-error')`, 2500, 25), `Suite 35 [${lang} ${vp}]: errScanCleanPreview did not render`);
      s35AssertNotice("errScanCleanPreview", lang, vp, await s35MeasureEl('.scanclean-error'), exp.errScanCleanPreview, { requireCenter: false });
      await evalJs(`window.__E2E_FAIL_ALWAYS__ = null`);
      await evalJs(`document.querySelector('.scanclean-card .modal-head .icon-btn')?.click()`);
      assert(await waitForCond(`!document.querySelector('.scanclean-card')`, 1500, 25), `Suite 35 [${lang} ${vp}]: ScanCleanModal did not close after errScanCleanPreview`);

      // Close this pass's temporary test tab cleanly
      await evalJs(`document.querySelectorAll('.doc-tab-close')[document.querySelectorAll('.doc-tab-close').length - 1]?.click()`);
      await sleep(60);
      await evalJs(`document.querySelector('[data-tool="confirm-discard"]')?.click()`);
      await sleep(60);
    }

    await send("Emulation.setDeviceMetricsOverride", { width: 1360, height: 860, deviceScaleFactor: 1, mobile: false });
    assert(exceptions.length === 0, `Suite 35: Uncaught JS exceptions: ${JSON.stringify(exceptions)}`);
    console.log(`SUITE 35 PASS: ${s35Checked} UI Notification & Error Checks at 1360x860 & 960x620 VI/EN (${((Date.now() - s35Start) / 1000).toFixed(1)}s)`);

    }
    if (await startPart("36-37")) {
    // =========================================================================
    // SUITE 36: Add Page, Delete Page & Delete Blank Pages (VI/EN, 1366x768)
    // =========================================================================
    const VI_DIACRITICS_RE = /[àáạảãâầấậẩẫăằắặẳẵèéẹẻẽêềếệểễìíịỉĩòóọỏõôồốộổỗơờớợởỡùúụủũưừứựửữỳýỵỷỹđ]/i;
    await send("Emulation.setDeviceMetricsOverride", {
      width: 1366,
      height: 768,
      deviceScaleFactor: 1,
      mobile: false,
    });
    // Ensure light theme and Select (View) mode for visual consistency and screenshots
    const curTheme36 = await evalJs(`document.documentElement.getAttribute('data-theme') || 'light'`);
    if (curTheme36 !== "light") {
      await evalJs(`document.querySelector('[data-tool="toggle-theme"]')?.click()`);
      await sleep(80);
    }
    await evalJs(`document.querySelector('[data-tool="mode-view"]')?.click()`);
    await sleep(60);

    for (const lang of ["vi", "en"]) {
      const wantLang = lang;
      const curLang = await evalJs(`document.querySelector('[data-tool="toggle-lang"]')?.textContent?.trim()?.toLowerCase() === 'vi' ? 'vi' : 'en'`);
      if (curLang !== wantLang) {
        await evalJs(`document.querySelector('[data-tool="toggle-lang"]')?.click()`);
        await sleep(100);
      }

      // Open a fresh 10-page document
      await evalJs(`window.__NEXT_PICK_PDF__ = "C:\\\\Temp\\\\PageTools_${lang}.pdf"`);
      await evalJs(`document.querySelector('[data-ribbon-tab="home"]')?.click()`);
      await sleep(60);
      await evalJs(`document.querySelector('[data-tool="open-file"]')?.click()`);
      assert(
        await waitForCond(`document.querySelector('.status-page-nav')?.textContent?.includes('/ 10')`, 2500, 30),
        `Suite 36 [${lang}]: Failed to open 10-page document`
      );

      // Switch to Pages tab and check 3 buttons order + zero horizontal overflow at 1366x768
      await evalJs(`document.querySelector('[data-ribbon-tab="page"]')?.click()`);
      await sleep(100);

      const ribbonInfo = await evalJs(`(() => {
        const bar = document.querySelector('.ribbon-bar');
        const barRect = bar.getBoundingClientRect();
        const btns = Array.from(bar.querySelectorAll('button[data-tool]'));
        const tools = btns.map(b => b.getAttribute('data-tool'));
        const clipped = btns.filter(b => b.getBoundingClientRect().right > barRect.right + 1).map(b => b.getAttribute('data-tool'));
        return {
          scrollWidth: Math.round(bar.scrollWidth),
          clientWidth: Math.round(bar.clientWidth),
          clipped,
          tools,
          barText: bar.innerText,
          addLabel: document.querySelector('[data-tool="add-page"]')?.textContent?.trim(),
          delLabel: document.querySelector('[data-tool="delete-page"]')?.textContent?.trim(),
          blankLabel: document.querySelector('[data-tool="blank-pages"]')?.textContent?.trim(),
          addTip: document.querySelector('[data-tool="add-page"]')?.getAttribute('title') || document.querySelector('[data-tool="add-page"]')?.getAttribute('data-tooltip') || '',
          delTip: document.querySelector('[data-tool="delete-page"]')?.getAttribute('title') || document.querySelector('[data-tool="delete-page"]')?.getAttribute('data-tooltip') || '',
          blankTip: document.querySelector('[data-tool="blank-pages"]')?.getAttribute('title') || document.querySelector('[data-tool="blank-pages"]')?.getAttribute('data-tooltip') || '',
          delDisabled: !!document.querySelector('[data-tool="delete-page"]')?.disabled,
          blankDisabled: !!document.querySelector('[data-tool="blank-pages"]')?.disabled,
        };
      })()`);

      assert(
        ribbonInfo.scrollWidth <= ribbonInfo.clientWidth && ribbonInfo.clipped.length === 0,
        `Suite 36 [${lang}]: Pages ribbon overflows horizontally at 1366x768: ${JSON.stringify(ribbonInfo)}`
      );
      const orgPos = ribbonInfo.tools.indexOf("organize");
      assert(
        orgPos >= 0 &&
          ribbonInfo.tools[orgPos + 1] === "add-page" &&
          ribbonInfo.tools[orgPos + 2] === "add-page-menu-btn" &&
          ribbonInfo.tools[orgPos + 3] === "delete-page" &&
          ribbonInfo.tools[orgPos + 4] === "blank-pages",
        `Suite 36 [${lang}]: Unexpected Pages ribbon button order: ${JSON.stringify(ribbonInfo.tools)}`
      );
      assert(
        !ribbonInfo.delDisabled && !ribbonInfo.blankDisabled,
        `Suite 36 [${lang}]: Delete Page and Delete Blank Pages must be enabled on 10-page PDF`
      );
      if (lang === "vi") {
        assert(ribbonInfo.addLabel === "Thêm trang", `Suite 36 [vi]: addLabel=${ribbonInfo.addLabel}`);
        assert(ribbonInfo.delLabel === "Xóa trang", `Suite 36 [vi]: delLabel=${ribbonInfo.delLabel}`);
        assert(ribbonInfo.blankLabel === "Xóa trang trắng", `Suite 36 [vi]: blankLabel=${ribbonInfo.blankLabel}`);
        assert(ribbonInfo.addTip === "Thêm trang trắng sau trang đang xem", `Suite 36 [vi]: addTip=${ribbonInfo.addTip}`);
        assert(ribbonInfo.delTip === "Xóa trang đang xem", `Suite 36 [vi]: delTip=${ribbonInfo.delTip}`);
        assert(ribbonInfo.blankTip === "Tìm trang trắng và xem lại trước khi xóa", `Suite 36 [vi]: blankTip=${ribbonInfo.blankTip}`);
        if (shotDir) await waitForCond(`!document.querySelector('.toast')`, 4500, 50);
        await captureShot("ribbon-page-tab-vi.png");
      } else {
        assert(ribbonInfo.addLabel === "Add Page", `Suite 36 [en]: addLabel=${ribbonInfo.addLabel}`);
        assert(ribbonInfo.delLabel === "Delete Page", `Suite 36 [en]: delLabel=${ribbonInfo.delLabel}`);
        assert(ribbonInfo.blankLabel === "Delete Blank Pages", `Suite 36 [en]: blankLabel=${ribbonInfo.blankLabel}`);
        assert(ribbonInfo.addTip === "Add a blank page after the current page", `Suite 36 [en]: addTip=${ribbonInfo.addTip}`);
        assert(ribbonInfo.delTip === "Delete the current page", `Suite 36 [en]: delTip=${ribbonInfo.delTip}`);
        assert(ribbonInfo.blankTip === "Find blank pages and review them before deleting", `Suite 36 [en]: blankTip=${ribbonInfo.blankTip}`);
        assert(!VI_DIACRITICS_RE.test(ribbonInfo.barText), `Suite 36 [en]: Vietnamese text leaked into EN Pages ribbon: ${ribbonInfo.barText}`);
      }

      // Add Page dropdown menu: not clipped, closes on Esc and outside click
      await evalJs(`document.querySelector('[data-tool="add-page-menu-btn"]')?.click()`);
      assert(await waitForCond(`!!document.querySelector('[data-tool="add-page-menu"]')`, 1200, 20), `Suite 36 [${lang}]: Add Page menu did not open`);
      const menuGeom = await evalJs(`(() => {
        const menu = document.querySelector('[data-tool="add-page-menu"]');
        const bar = document.querySelector('.ribbon-bar');
        const mr = menu.getBoundingClientRect();
        const br = bar.getBoundingClientRect();
        return {
          left: mr.left, top: mr.top, right: mr.right, bottom: mr.bottom,
          barBottom: br.bottom,
          btnBottom: document.querySelector('[data-tool="add-page-menu-btn"]').getBoundingClientRect().bottom,
          afterText: document.querySelector('[data-tool="add-page-after"]')?.textContent?.trim(),
          beforeText: document.querySelector('[data-tool="add-page-before"]')?.textContent?.trim(),
          menuText: menu.innerText,
        };
      })()`);
      assert(
        menuGeom.top >= menuGeom.btnBottom &&
          menuGeom.top <= menuGeom.btnBottom + 8 &&
          menuGeom.bottom > menuGeom.barBottom + 20 &&
          menuGeom.left >= 0 &&
          menuGeom.right <= 1366 &&
          menuGeom.bottom <= 768,
        `Suite 36 [${lang}]: Add Page menu clipped or misplaced: ${JSON.stringify(menuGeom)}`
      );
      if (lang === "vi") {
        assert(menuGeom.afterText === "Thêm trang trắng phía sau", `Suite 36 [vi]: afterText=${menuGeom.afterText}`);
        assert(menuGeom.beforeText === "Thêm trang trắng phía trước", `Suite 36 [vi]: beforeText=${menuGeom.beforeText}`);
        await captureShot("add-page-menu-vi.png");
      } else {
        assert(menuGeom.afterText === "Blank page after this one", `Suite 36 [en]: afterText=${menuGeom.afterText}`);
        assert(menuGeom.beforeText === "Blank page before this one", `Suite 36 [en]: beforeText=${menuGeom.beforeText}`);
        assert(!VI_DIACRITICS_RE.test(menuGeom.menuText), `Suite 36 [en]: Vietnamese leaked in Add Page menu: ${menuGeom.menuText}`);
      }

      // Close menu via Escape
      await keyPress("Escape", "Escape");
      assert(await waitForCond(`!document.querySelector('[data-tool="add-page-menu"]')`, 1000, 20), `Suite 36 [${lang}]: Esc did not close Add Page menu`);

      // Re-open menu and close via outside click
      await evalJs(`document.querySelector('[data-tool="add-page-menu-btn"]')?.click()`);
      assert(await waitForCond(`!!document.querySelector('[data-tool="add-page-menu"]')`, 1000, 20), `Suite 36 [${lang}]: Add Page menu did not reopen`);
      await mouseDown(900, 500);
      await mouseUp(900, 500);
      assert(await waitForCond(`!document.querySelector('[data-tool="add-page-menu"]')`, 1000, 20), `Suite 36 [${lang}]: Outside click did not close Add Page menu`);

      // Insert blank page BEFORE page 1 via menu -> stays on page 1, count becomes 11
      await evalJs(`window.__E2E_CALLS__ = []`);
      await evalJs(`document.querySelector('[data-tool="add-page-menu-btn"]')?.click()`);
      await sleep(50);
      await evalJs(`document.querySelector('[data-tool="add-page-before"]')?.click()`);
      assert(
        await waitForCond(`document.querySelector('.status-page-nav')?.textContent?.includes('/ 11')`, 1500, 25),
        `Suite 36 [${lang}]: Page count did not update to 11 after insert before`
      );
      const afterInsertBefore = await evalJs(`({
        call: window.__E2E_CALLS__.find(c => c.cmd === 'insert_blank_page')?.args,
        page: document.querySelector('.status-page-input')?.value,
        toast: document.querySelector('.toast')?.textContent?.trim(),
      })`);
      assert(
        afterInsertBefore.call?.at === 0 && afterInsertBefore.call?.like === 0 && afterInsertBefore.page === "1",
        `Suite 36 [${lang}]: Insert before mismatch: ${JSON.stringify(afterInsertBefore)}`
      );
      const expAdd1 = lang === "vi" ? "Đã thêm trang\u00A01" : "Page\u00A01 added";
      assert(afterInsertBefore.toast === expAdd1, `Suite 36 [${lang}]: Expected toast '${expAdd1}', got '${afterInsertBefore.toast}'`);

      // Click Add Page main button -> inserts AFTER page 1 (at index 1), jumps to page 2, count becomes 12
      await evalJs(`window.__E2E_CALLS__ = []`);
      await evalJs(`document.querySelector('[data-tool="add-page"]')?.click()`);
      assert(
        await waitForCond(`document.querySelector('.status-page-nav')?.textContent?.includes('/ 12')`, 1500, 25),
        `Suite 36 [${lang}]: Page count did not update to 12 after Add Page`
      );
      const afterInsertAfter = await evalJs(`({
        call: window.__E2E_CALLS__.find(c => c.cmd === 'insert_blank_page')?.args,
        page: document.querySelector('.status-page-input')?.value,
        toast: document.querySelector('.toast')?.textContent?.trim(),
      })`);
      assert(
        afterInsertAfter.call?.at === 1 && afterInsertAfter.call?.like === 0 && afterInsertAfter.page === "2",
        `Suite 36 [${lang}]: Add Page after mismatch: ${JSON.stringify(afterInsertAfter)}`
      );
      const expAdd2 = lang === "vi" ? "Đã thêm trang\u00A02" : "Page\u00A02 added";
      assert(afterInsertAfter.toast === expAdd2, `Suite 36 [${lang}]: Expected toast '${expAdd2}', got '${afterInsertAfter.toast}'`);

      // Click Delete Page on page 2 -> no confirm modal, count becomes 11, stands on page 2 (next page)
      await evalJs(`window.__E2E_CALLS__ = []`);
      await evalJs(`document.querySelector('[data-tool="delete-page"]')?.click()`);
      assert(
        await waitForCond(`document.querySelector('.status-page-nav')?.textContent?.includes('/ 11')`, 1500, 25),
        `Suite 36 [${lang}]: Page count did not update to 11 after deleting page 2`
      );
      const afterDelMid = await evalJs(`({
        call: window.__E2E_CALLS__.find(c => c.cmd === 'delete_pages')?.args,
        page: document.querySelector('.status-page-input')?.value,
        toast: document.querySelector('.toast')?.textContent?.trim(),
      })`);
      assert(
        JSON.stringify(afterDelMid.call?.pages) === "[1]" && afterDelMid.page === "2",
        `Suite 36 [${lang}]: Delete middle page mismatch: ${JSON.stringify(afterDelMid)}`
      );
      const expDel2 = lang === "vi" ? "Đã xóa trang\u00A02" : "Page\u00A02 deleted";
      assert(afterDelMid.toast === expDel2, `Suite 36 [${lang}]: Expected toast '${expDel2}', got '${afterDelMid.toast}'`);

      // Jump to last page (11) and delete it -> count becomes 10, stands on new last page (10)
      await evalJs(`(() => {
        const inp = document.querySelector('.status-page-input');
        const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
        set.call(inp, '11');
        inp.dispatchEvent(new Event('input', { bubbles: true }));
        inp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      })()`);
      assert(
        await waitForCond(`document.querySelector('.status-page-input')?.value === '11'`, 1500, 25),
        `Suite 36 [${lang}]: Could not jump to page 11`
      );
      await evalJs(`window.__E2E_CALLS__ = []`);
      await evalJs(`document.querySelector('[data-tool="delete-page"]')?.click()`);
      assert(
        await waitForCond(`document.querySelector('.status-page-nav')?.textContent?.includes('/ 10')`, 1500, 25),
        `Suite 36 [${lang}]: Page count did not update to 10 after deleting last page`
      );
      const afterDelLast = await evalJs(`({
        call: window.__E2E_CALLS__.find(c => c.cmd === 'delete_pages')?.args,
        page: document.querySelector('.status-page-input')?.value,
        toast: document.querySelector('.toast')?.textContent?.trim(),
      })`);
      assert(
        JSON.stringify(afterDelLast.call?.pages) === "[10]" && afterDelLast.page === "10",
        `Suite 36 [${lang}]: Delete last page mismatch: ${JSON.stringify(afterDelLast)}`
      );

      // The Delete button on a page removes just that page; the window stays for the pages left.
      await evalJs(`window.__E2E_CALLS__ = []`);
      await evalJs(`window.__E2E_BLANK_PAGES__ = [{ page_index: 1, kind: "blank" }, { page_index: 4, kind: "blank" }, { page_index: 7, kind: "blank" }]`);
      await evalJs(`document.querySelector('[data-tool="blank-pages"]')?.click()`);
      assert(await waitForCond(`!!document.querySelector('[data-tool="blankpages-delete-one-2"]')`, 2000, 25), `Suite 36 [${lang}]: No Delete button on page 2`);
      await sleep(160);
      const realClick = async (tool, clickCount = 1) => {
        const p = await evalJs(`(() => { const r = document.querySelector('[data-tool="${tool}"]').getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
        for (const type of ["mousePressed", "mouseReleased"]) await send("Input.dispatchMouseEvent", { type, ...p, button: "left", clickCount });
      };
      await realClick("blankpages-delete-one-2");
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="blankpages-delete-one-4"]') && !document.querySelector('[data-tool="blankpages-delete-one-2"]')`, 2000, 25),
        `Suite 36 [${lang}]: Page 5 must become page 4 after page 2 is deleted`
      );
      assert(
        await evalJs(`!!document.querySelector('[data-tool="blankpages-check-4"]')?.checked && document.querySelector('.status-page-nav')?.textContent?.includes('/ 9')`),
        `Suite 36 [${lang}]: The page left must stay ticked and the document must have 9 pages`
      );
      await realClick("blankpages-delete-one-4", 2); // second click of a double click
      await sleep(120);
      assert(
        await evalJs(`!!document.querySelector('[data-tool="blankpages-delete-one-4"]') && !!document.querySelector('.toast')`),
        `Suite 36 [${lang}]: A double click must delete one page only, with its notice still showing`
      );
      await realClick("blankpages-delete"); // the notice must not cover the main button
      assert(
        await waitForCond(`!document.querySelector('[data-tool="blankpages-modal"]') && document.querySelector('.status-page-nav')?.textContent?.includes('/ 7')`, 2000, 25),
        `Suite 36 [${lang}]: The main button must delete the pages left and close the window`
      );
      const oneByOne = await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'delete_pages').map(c => c.args.pages)`);
      assert(JSON.stringify(oneByOne) === "[[1],[3,6]]", `Suite 36 [${lang}]: Expected delete_pages [1] then [3,6], got ${JSON.stringify(oneByOne)}`);
      for (let i = 0; i < 3; i++) await evalJs(`document.querySelector('[data-tool="add-page"]')?.click()`).then(() => sleep(200));
      assert(await waitForCond(`document.querySelector('.status-page-nav')?.textContent?.includes('/ 10')`, 2000, 25), `Suite 36 [${lang}]: Could not add three pages back`);

      // BlankPagesModal: mix of blank (2, 5, 6) + nearly (9)
      await evalJs(`window.__E2E_CALLS__ = []`);
      await evalJs(`window.__E2E_BLANK_PAGES__ = [
        { page_index: 1, kind: "blank" },
        { page_index: 4, kind: "blank" },
        { page_index: 5, kind: "blank" },
        { page_index: 8, kind: "nearly" }
      ]`);
      await evalJs(`document.querySelector('[data-tool="blank-pages"]')?.click()`);
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="blankpages-found"]')`, 2000, 25),
        `Suite 36 [${lang}]: BlankPagesModal did not display results`
      );
      await sleep(160);

      const modalState = await evalJs(`(() => {
        const modal = document.querySelector('[data-tool="blankpages-modal"]');
        return {
          foundText: document.querySelector('[data-tool="blankpages-found"]')?.textContent?.trim(),
          nearlyText: document.querySelector('[data-tool="blankpages-nearly-summary"]')?.textContent?.trim(),
          nearlyTag: document.querySelector('[data-tool="blankpages-nearly-tag"]')?.textContent?.trim(),
          delBtnText: document.querySelector('[data-tool="blankpages-delete"]')?.textContent?.trim(),
          delBtnDisabled: !!document.querySelector('[data-tool="blankpages-delete"]')?.disabled,
          c2: !!document.querySelector('[data-tool="blankpages-check-2"]')?.checked,
          c5: !!document.querySelector('[data-tool="blankpages-check-5"]')?.checked,
          c6: !!document.querySelector('[data-tool="blankpages-check-6"]')?.checked,
          c9: !!document.querySelector('[data-tool="blankpages-check-9"]')?.checked,
          markedSheets: document.querySelectorAll('.blankpages-sheet-marked').length,
          deleteOne: document.querySelectorAll('button[data-tool^="blankpages-delete-one-"]:not(:disabled)').length,
          modalText: modal?.innerText || '',
        };
      })()`);

      assert(
        modalState.c2 && modalState.c5 && modalState.c6 && !modalState.c9 && !modalState.delBtnDisabled,
        `Suite 36 [${lang}]: Pre-checked blank vs unchecked nearly failed: ${JSON.stringify(modalState)}`
      );
      assert(
        modalState.markedSheets === 3 && modalState.deleteOne === 4,
        `Suite 36 [${lang}]: Expected 3 marked preview sheets and 4 Delete buttons, got ${JSON.stringify(modalState)}`
      );
      if (lang === "vi") {
        assert(modalState.foundText === "Tìm thấy\u00A03 trang trắng:\u00A02, 5–6", `Suite 36 [vi]: foundText=${modalState.foundText}`);
        assert(modalState.nearlyText === "Gần trắng, cần xem lại:\u00A09", `Suite 36 [vi]: nearlyText=${modalState.nearlyText}`);
        assert(modalState.nearlyTag === "Gần trắng", `Suite 36 [vi]: nearlyTag=${modalState.nearlyTag}`);
        assert(modalState.delBtnText === "Xóa\u00A03 trang", `Suite 36 [vi]: delBtnText=${modalState.delBtnText}`);
        if (shotDir) await waitForCond(`!document.querySelector('.toast')`, 4500, 50);
        await captureShot("blank-pages-modal-vi.png");
      } else {
        assert(modalState.foundText === "3 blank pages found:\u00A02, 5–6", `Suite 36 [en]: foundText=${modalState.foundText}`);
        assert(modalState.nearlyText === "Nearly blank, please check:\u00A09", `Suite 36 [en]: nearlyText=${modalState.nearlyText}`);
        assert(modalState.nearlyTag === "Nearly blank", `Suite 36 [en]: nearlyTag=${modalState.nearlyTag}`);
        assert(modalState.delBtnText === "Delete\u00A03 pages", `Suite 36 [en]: delBtnText=${modalState.delBtnText}`);
        assert(!VI_DIACRITICS_RE.test(modalState.modalText), `Suite 36 [en]: Vietnamese text leaked into EN BlankPagesModal: ${modalState.modalText}`);
      }

      // Uncheck 5 and 6 -> 1 page selected (checks EN singular 'Delete 1 page'), then uncheck 2 -> 0 selected disables Delete
      await evalJs(`document.querySelector('[data-tool="blankpages-check-5"]')?.click()`);
      await evalJs(`document.querySelector('[data-tool="blankpages-check-6"]')?.click()`);
      await sleep(50);
      const oneSelected = await evalJs(`({
        text: document.querySelector('[data-tool="blankpages-delete"]')?.textContent?.trim(),
        disabled: !!document.querySelector('[data-tool="blankpages-delete"]')?.disabled,
      })`);
      const expDel1 = lang === "vi" ? "Xóa\u00A01 trang" : "Delete\u00A01 page";
      assert(oneSelected.text === expDel1 && !oneSelected.disabled, `Suite 36 [${lang}]: 1-selected button mismatch: ${JSON.stringify(oneSelected)}`);

      await evalJs(`document.querySelector('[data-tool="blankpages-check-2"]')?.click()`);
      await sleep(50);
      const zeroSelected = await evalJs(`({
        disabled: !!document.querySelector('[data-tool="blankpages-delete"]')?.disabled,
      })`);
      assert(zeroSelected.disabled, `Suite 36 [${lang}]: Delete button must be disabled when 0 pages selected`);

      // Click row 9 -> jumps right preview to page 9
      await evalJs(`document.querySelector('[data-tool="blankpages-row-9"]')?.click()`);
      await sleep(50);
      assert(
        await evalJs(`document.querySelector('[data-tool="blankpages-row-9"]')?.classList.contains('active')`),
        `Suite 36 [${lang}]: Clicking row 9 did not activate it`
      );

      // Select all 4 found pages and delete in ONE delete_pages call
      await evalJs(`document.querySelector('[data-tool="blankpages-select-all"]')?.click()`);
      await sleep(50);
      await evalJs(`window.__E2E_CALLS__ = []`);
      await evalJs(`document.querySelector('[data-tool="blankpages-delete"]')?.click()`);
      assert(
        await waitForCond(`!document.querySelector('[data-tool="blankpages-modal"]') && document.querySelector('.status-page-nav')?.textContent?.includes('/ 6')`, 2000, 25),
        `Suite 36 [${lang}]: BlankPagesModal delete failed to close or update page count to 6`
      );
      const bulkDelInfo = await evalJs(`({
        calls: window.__E2E_CALLS__.filter(c => c.cmd === 'delete_pages').map(c => c.args.pages),
        toast: document.querySelector('.toast')?.textContent?.trim(),
      })`);
      assert(
        bulkDelInfo.calls.length === 1 && JSON.stringify(bulkDelInfo.calls[0]) === "[1,4,5,8]",
        `Suite 36 [${lang}]: Expected single delete_pages([1,4,5,8]), got ${JSON.stringify(bulkDelInfo)}`
      );
      const expBulkToast = lang === "vi" ? "Đã xóa\u00A04 trang trắng" : "4 blank pages deleted";
      assert(bulkDelInfo.toast === expBulkToast, `Suite 36 [${lang}]: Expected toast '${expBulkToast}', got '${bulkDelInfo.toast}'`);

      // Select-all-pages-of-doc guard: 6 pages left, mark all 6 found (5 blank + 1 nearly)
      await evalJs(`window.__E2E_BLANK_PAGES__ = [
        { page_index: 0, kind: "blank" },
        { page_index: 1, kind: "blank" },
        { page_index: 2, kind: "blank" },
        { page_index: 3, kind: "blank" },
        { page_index: 4, kind: "blank" },
        { page_index: 5, kind: "nearly" }
      ]`);
      await evalJs(`document.querySelector('[data-tool="blank-pages"]')?.click()`);
      assert(await waitForCond(`!!document.querySelector('[data-tool="blankpages-select-all"]')`, 1500, 25), `Suite 36 [${lang}]: BlankPagesModal did not open for keep-one test`);
      await evalJs(`document.querySelector('[data-tool="blankpages-select-all"]')?.click()`);
      await sleep(50);
      const keepOneState = await evalJs(`({
        disabled: !!document.querySelector('[data-tool="blankpages-delete"]')?.disabled,
        msg: document.querySelector('[data-tool="blankpages-keep-one"]')?.textContent?.trim(),
      })`);
      const expKeepOne = lang === "vi" ? "Tệp phải còn ít nhất một trang." : "The file must keep at least one page.";
      assert(
        keepOneState.disabled && keepOneState.msg === expKeepOne,
        `Suite 36 [${lang}]: Keep-at-least-one guard failed: ${JSON.stringify(keepOneState)}`
      );

      // Uncheck 1 page (page 6) -> delete 5 pages -> 1 page remains -> Delete Page ribbon button becomes disabled!
      await evalJs(`document.querySelector('[data-tool="blankpages-check-6"]')?.click()`);
      await sleep(40);
      await evalJs(`document.querySelector('[data-tool="blankpages-delete"]')?.click()`);
      assert(
        await waitForCond(`!document.querySelector('[data-tool="blankpages-modal"]') && document.querySelector('.status-page-nav')?.textContent?.includes('/ 1')`, 2000, 25),
        `Suite 36 [${lang}]: Failed to reduce document to 1 page`
      );
      assert(
        await evalJs(`!!document.querySelector('[data-tool="delete-page"]')?.disabled`),
        `Suite 36 [${lang}]: Delete Page button must be disabled when only 1 page remains`
      );

      // No blank pages found state: clear message + ONLY Close button
      await evalJs(`window.__E2E_BLANK_PAGES__ = []`);
      await evalJs(`document.querySelector('[data-tool="blank-pages"]')?.click()`);
      assert(await waitForCond(`!!document.querySelector('[data-tool="blankpages-empty"]')`, 1500, 25), `Suite 36 [${lang}]: Empty state did not render`);
      const emptyState = await evalJs(`({
        msg: document.querySelector('[data-tool="blankpages-empty"]')?.textContent?.trim(),
        footBtns: Array.from(document.querySelectorAll('[data-tool="blankpages-modal"] .modal-foot button')).map(b => ({
          tool: b.getAttribute('data-tool'),
          text: b.textContent?.trim()
        })),
        modalText: document.querySelector('[data-tool="blankpages-modal"]')?.innerText || '',
      })`);
      const expNone = lang === "vi" ? "Không tìm thấy trang trắng" : "No blank pages found";
      const expClose = lang === "vi" ? "Đóng" : "Close";
      assert(
        emptyState.msg === expNone &&
          emptyState.footBtns.length === 1 &&
          emptyState.footBtns[0].tool === "blankpages-close" &&
          emptyState.footBtns[0].text === expClose,
        `Suite 36 [${lang}]: Empty state mismatch: ${JSON.stringify(emptyState)}`
      );
      if (lang === "en") {
        assert(!VI_DIACRITICS_RE.test(emptyState.modalText), `Suite 36 [en]: Vietnamese text leaked in empty BlankPagesModal: ${emptyState.modalText}`);
      }
      await evalJs(`document.querySelector('[data-tool="blankpages-close"]')?.click()`);
      assert(await waitForCond(`!document.querySelector('[data-tool="blankpages-modal"]')`, 1000, 20), `Suite 36 [${lang}]: Close button did not close empty BlankPagesModal`);

      // Close test tab (discard changes)
      await evalJs(`document.querySelectorAll('.doc-tab-close')[document.querySelectorAll('.doc-tab-close').length - 1]?.click()`);
      await sleep(70);
      await evalJs(`document.querySelector('[data-tool="confirm-discard"]')?.click()`);
      await sleep(80);
    }

    await send("Emulation.setDeviceMetricsOverride", { width: 1360, height: 860, deviceScaleFactor: 1, mobile: false });
    assert(exceptions.length === 0, `Suite 36: Uncaught JS exceptions: ${JSON.stringify(exceptions)}`);
    console.log("SUITE 36 PASS: Add Page, Delete Page & Delete Blank Pages (VI/EN, 1366x768, 0 overflow, 0 VI leak)");

    // SUITE 37: In-Page Image Text Selection (Dwell, Fast Scroll, Drag-Copy, Pending Drag Label & Silent Errors)
    // =========================================================================
    await evalJs(`(() => {
      window.__E2E_COPIED_TEXT__ = "";
      try {
        const origClip = navigator.clipboard;
        Object.defineProperty(navigator, "clipboard", {
          configurable: true,
          value: {
            writeText: (txt) => {
              window.__E2E_COPIED_TEXT__ = String(txt);
              return origClip?.writeText ? origClip.writeText(txt).catch(() => {}) : Promise.resolve();
            }
          }
        });
      } catch {}
      window.__E2E_IMAGE_OCR_CFG__ = {
        hold: false,
        delayMs: 0,
        pages: {
          0: { hasImages: true, ocrText: "Trang mot" },
          1: { hasImages: true, ocrText: "Trang hai" },
          2: { hasImages: true, ocrText: "Trang ba" },
          3: { hasImages: true, ocrText: "Quyết định phê duyệt dự toán" },
          4: { hasImages: true, ocrText: "Biên bản nghiệm thu công trình" },
          5: { hasImages: true, ocrText: "Approved engineering specification" },
          6: { hasImages: true, ocrText: "" },
          7: { hasImages: true, fail: true }
        }
      };
      window.__NEXT_PICK_PDF__ = "C:\\\\Temp\\\\ImageTextScan.pdf";
    })()`);
    // Open a clean 10-page document in Select mode (view)
    await evalJs(`document.querySelector('[data-tool="qat-open"]').click()`);
    await sleep(160);
    await evalJs(`document.querySelector('[data-ribbon-tab="home"]').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="mode-view"]').click()`);
    await sleep(60);
    // Switch to Single-Page mode so page jumping & .page-stage coordinates are exact
    await evalJs(`if (!document.querySelector('.canvas-viewport.single-page')) document.querySelector('[data-tool="scroll-mode"]')?.click()`);
    await sleep(60);
    await evalJs(`window.__E2E_CALLS__ = []`);

    const jumpPage36 = async (pageNum) => {
      await evalJs(`(() => {
        const inp = document.querySelector('.status-page-input');
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
        setter.call(inp, ${JSON.stringify(String(pageNum))});
        inp.dispatchEvent(new Event('input', { bubbles: true }));
        inp.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      })()`);
    };

    // 1. Fast flipping across pages 1 -> 2 -> 3 -> 4 (< 120 ms each): skipped pages must NOT invoke get_page_image_text_map
    await jumpPage36(2);
    await sleep(90);
    await jumpPage36(3);
    await sleep(90);
    await jumpPage36(4);
    await sleep(120);
    const fastCalls = await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'get_page_image_text_map').map(c => c.args.pageIndex)`);
    assert(fastCalls.length === 0, `Suite 37: Fast page flip should not invoke get_page_image_text_map, got ${JSON.stringify(fastCalls)}`);

    // 2. Dwell on page 4 (index 3) > 600 ms -> triggers get_page_image_text_map once for page 3, doc stays clean
    await sleep(680);
    const dwellCalls = await evalJs(`window.__E2E_CALLS__.filter(c => c.cmd === 'get_page_image_text_map').map(c => c.args.pageIndex)`);
    assert(
      dwellCalls.length === 1 && dwellCalls[0] === 3,
      `Suite 37: Expected exactly 1 dwell call for page 3, got ${JSON.stringify(dwellCalls)}`
    );
    assert(
      await evalJs(`!document.querySelector('.doc-tab.active')?.textContent?.includes('*')`),
      "Suite 37: Image text recognition must NOT mark document dirty"
    );

    // Drag-select across the recognized line and Ctrl+C -> exact Vietnamese text copied
    const s36Stage4 = await evalJs(`(() => { const r = document.querySelector('.page-stage').getBoundingClientRect(); return { left: r.left, top: r.top, w: r.width, h: r.height }; })()`);
    await mouseMove(s36Stage4.left + s36Stage4.w * 0.12, s36Stage4.top + s36Stage4.h * 0.31, 0);
    await mouseDown(s36Stage4.left + s36Stage4.w * 0.12, s36Stage4.top + s36Stage4.h * 0.31);
    await mouseMove(s36Stage4.left + s36Stage4.w * 0.65, s36Stage4.top + s36Stage4.h * 0.315, 1);
    await mouseUp(s36Stage4.left + s36Stage4.w * 0.65, s36Stage4.top + s36Stage4.h * 0.315);
    await sleep(120);
    assert(
      (await evalJs(`document.querySelectorAll('.text-sel-rect').length`)) >= 1,
      "Suite 37: Drag selection on recognized image page produced no .text-sel-rect"
    );
    await keyPress("c", "KeyC", 2 /* Ctrl */);
    await sleep(100);
    const copied4 = await evalJs(`window.__E2E_COPIED_TEXT__`);
    assert(
      copied4 === "Quyết định phê duyệt dự toán",
      `Suite 37: Expected exact copied image text, got ${JSON.stringify(copied4)}`
    );

    // 3. Drag BEFORE OCR finishes (VI): shows bottom-edge badge "Đang đọc chữ trong ảnh…" and auto-applies selection on resolve
    if ((await evalJs(`document.documentElement.lang`)) !== "vi") {
      await evalJs(`document.querySelector('[data-tool="toggle-lang"]').click()`);
      await sleep(80);
    }
    await evalJs(`window.__E2E_IMAGE_OCR_CFG__.hold = true; window.__E2E_COPIED_TEXT__ = "";`);
    await jumpPage36(5);
    await sleep(120);
    const s36Stage5 = await evalJs(`(() => { const r = document.querySelector('.page-stage').getBoundingClientRect(); return { left: r.left, top: r.top, w: r.width, h: r.height }; })()`);
    await mouseMove(s36Stage5.left + s36Stage5.w * 0.12, s36Stage5.top + s36Stage5.h * 0.31, 0);
    await mouseDown(s36Stage5.left + s36Stage5.w * 0.12, s36Stage5.top + s36Stage5.h * 0.31);
    await mouseMove(s36Stage5.left + s36Stage5.w * 0.68, s36Stage5.top + s36Stage5.h * 0.315, 1);
    await mouseUp(s36Stage5.left + s36Stage5.w * 0.68, s36Stage5.top + s36Stage5.h * 0.315);
    await sleep(120);
    const viBadge = await evalJs(`(() => {
      const el = document.querySelector('[data-tool="image-ocr-status"]');
      if (!el) return null;
      const wrap = document.querySelector('.canvas-viewport-wrap')?.getBoundingClientRect();
      const r = el.getBoundingClientRect();
      return { text: el.textContent.trim(), bottomDist: wrap ? Math.abs(wrap.bottom - r.bottom) : 999 };
    })()`);
    assert(
      viBadge && viBadge.text === "Đang đọc chữ trong ảnh…" && viBadge.bottomDist < 60,
      `Suite 37: VI bottom-edge reading badge missing/misplaced: ${JSON.stringify(viBadge)}`
    );
    // Release held OCR -> badge clears and dragged selection applies automatically
    await evalJs(`window.__E2E_RELEASE_IMAGE_OCR__?.()`);
    await sleep(160);
    assert(
      !(await evalJs(`!!document.querySelector('[data-tool="image-ocr-status"]')`)),
      "Suite 37: Reading badge did not clear after OCR finished"
    );
    assert(
      (await evalJs(`document.querySelectorAll('.text-sel-rect').length`)) >= 1,
      "Suite 37: Pending drag selection was not applied after OCR finished"
    );
    await keyPress("c", "KeyC", 2 /* Ctrl */);
    await sleep(100);
    const copied5 = await evalJs(`window.__E2E_COPIED_TEXT__`);
    assert(
      copied5 === "Biên bản nghiệm thu công trình",
      `Suite 37: Pending drag auto-selection copied wrong text: ${JSON.stringify(copied5)}`
    );

    // 4. EN reading label check on page 6 (index 5)
    await evalJs(`document.querySelector('[data-tool="toggle-lang"]').click()`);
    await sleep(80);
    await evalJs(`window.__E2E_IMAGE_OCR_CFG__.hold = true;`);
    await jumpPage36(6);
    await sleep(120);
    const s36Stage6 = await evalJs(`(() => { const r = document.querySelector('.page-stage').getBoundingClientRect(); return { left: r.left, top: r.top, w: r.width, h: r.height }; })()`);
    await mouseMove(s36Stage6.left + s36Stage6.w * 0.12, s36Stage6.top + s36Stage6.h * 0.31, 0);
    await mouseDown(s36Stage6.left + s36Stage6.w * 0.12, s36Stage6.top + s36Stage6.h * 0.31);
    await mouseMove(s36Stage6.left + s36Stage6.w * 0.72, s36Stage6.top + s36Stage6.h * 0.315, 1);
    await mouseUp(s36Stage6.left + s36Stage6.w * 0.72, s36Stage6.top + s36Stage6.h * 0.315);
    await sleep(120);
    const enBadgeText = await evalJs(`document.querySelector('[data-tool="image-ocr-status"]')?.textContent?.trim()`);
    assert(
      enBadgeText === "Reading text in the image…",
      `Suite 37: EN reading badge mismatch: ${JSON.stringify(enBadgeText)}`
    );
    await evalJs(`window.__E2E_RELEASE_IMAGE_OCR__?.()`);
    await sleep(140);

    // 5. Empty OCR result (page 7 / index 6) and real OCR failure (page 8 / index 7) stay completely silent
    await evalJs(`window.__E2E_IMAGE_OCR_CFG__.hold = false;`);
    // Wait for any earlier Ctrl+C copy toast to fade before asserting silence on empty/error OCR
    await waitForCond(`!document.querySelector('.toast')`, 4500, 50);
    await evalJs(`window.__E2E_CALLS__ = []`);
    await jumpPage36(7);
    await sleep(750);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'get_page_image_text_map' && c.args.pageIndex === 6)`),
      "Suite 37: Empty image page 7 did not invoke get_page_image_text_map"
    );
    assert(
      !(await evalJs(`!!document.querySelector('.toast') || !!document.querySelector('.modal-backdrop')`)),
      "Suite 37: Empty image OCR must stay silent"
    );
    await jumpPage36(8);
    await sleep(750);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'get_page_image_text_map' && c.args.pageIndex === 7)`),
      "Suite 37: Failing image page 8 did not invoke get_page_image_text_map"
    );
    assert(
      !(await evalJs(`!!document.querySelector('.toast') || !!document.querySelector('.modal-backdrop')`)),
      "Suite 37: Failed image OCR must stay silent (console.error only, no dialog/toast)"
    );

    // 6. Highlight mode (annotate + highlight) also triggers image OCR after dwell
    await evalJs(`window.__E2E_IMAGE_OCR_CFG__.pages[8] = { hasImages: true, ocrText: "To sang chu trong anh" }; window.__E2E_CALLS__ = [];`);
    await evalJs(`document.querySelector('[data-ribbon-tab="review"]').click()`); // Comment tab
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="annot-highlight"]')?.click()`);
    await sleep(60);
    await jumpPage36(9);
    await sleep(750);
    assert(
      await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'get_page_image_text_map' && c.args.pageIndex === 8)`),
      "Suite 37: Highlight mode did not trigger background image OCR after dwell"
    );

    // Clean up Suite 37 mock & tab
    await evalJs(`window.__E2E_IMAGE_OCR_CFG__ = null;`);
    await evalJs(`document.querySelectorAll('.doc-tab-close')[document.querySelectorAll('.doc-tab-close').length - 1]?.click()`);
    await sleep(80);
    assert(exceptions.length === 0, `Suite 37: Uncaught JS exceptions: ${JSON.stringify(exceptions)}`);
    console.log("SUITE 37 PASS: In-Page Image Text Selection (Dwell, Fast Flip, Drag-Copy, Pending Drag Label & Silent Errors)");

    }
    if (await startPart("38-38")) {
    // =========================================================================
    // SUITE 38: Photos to Scan Modal (3 Entry Points, Quad Drag & Keyboard, Self-Intersection Guard,
    //           Style Toggle, Progress/Cancel/Error, Discard Confirm, 1366x768 Ribbon Fit, VI/EN)
    // =========================================================================
    await send("Emulation.setDeviceMetricsOverride", { width: 1366, height: 768, deviceScaleFactor: 1, mobile: false });
    await sleep(80);

    // Close all currently open tabs so we start on the empty Start screen
    while ((await evalJs(`document.querySelectorAll('.doc-tab').length`)) > 0) {
      await evalJs(`document.querySelector('.doc-tab-close')?.click()`);
      await sleep(70);
      if (await evalJs(`!!document.querySelector('[data-tool="confirm-discard"]')`)) {
        await evalJs(`document.querySelector('[data-tool="confirm-discard"]')?.click()`);
        await sleep(70);
      }
    }

    const VI_RE_38 = /[àáảãạăắằẳẵặâấầẩẫậèéẻẽẹêếềểễệìíỉĩịòóỏõọôốồổỗộơớờởỡợùúủũụưứừửữựỳýỷỹỵđĐ]/;

    for (const lang of ["vi", "en"]) {
      const curLang = await evalJs(`document.documentElement.lang`);
      if (curLang !== lang) {
        await evalJs(`document.querySelector('[data-tool="toggle-lang"]')?.click()`);
        await sleep(80);
      }

      // 1. Entry point #1: Pages ribbon visible with NO open file, zero horizontal overflow at 1366x768
      await evalJs(`document.querySelector('[data-ribbon-tab="home"]')?.click()`);
      await sleep(100);
      const ribbon38 = await evalJs(`(() => {
        const bar = document.querySelector('.ribbon-bar');
        const barRect = bar.getBoundingClientRect();
        const btns = Array.from(bar.querySelectorAll('button[data-tool]'));
        const tools = btns.map(b => b.getAttribute('data-tool'));
        const clipped = btns.filter(b => b.getBoundingClientRect().right > barRect.right + 1).map(b => b.getAttribute('data-tool'));
        const ps = document.querySelector('[data-tool="page-photo-scan"]');
        return {
          openTabs: document.querySelectorAll('.doc-tab').length,
          scrollWidth: Math.round(bar.scrollWidth),
          clientWidth: Math.round(bar.clientWidth),
          clipped,
          tools,
          barText: bar.innerText,
          label: ps?.textContent?.trim(),
          tip: ps?.getAttribute('title') || ps?.getAttribute('data-tooltip') || '',
          disabled: !!ps?.disabled,
        };
      })()`);
      assert(ribbon38.openTabs === 0, `Suite 38 [${lang}]: Expected 0 open tabs on Start screen`);
      assert(
        ribbon38.scrollWidth <= ribbon38.clientWidth && ribbon38.clipped.length === 0,
        `Suite 38 [${lang}]: Home ribbon overflows at 1366x768: ${JSON.stringify(ribbon38)}`
      );
      const scPos = ribbon38.tools.indexOf("open-scan-clean");
      assert(
        scPos >= 0 && ribbon38.tools[scPos + 1] === "page-photo-scan" && !ribbon38.disabled,
        `Suite 38 [${lang}]: page-photo-scan must be enabled right after open-scan-clean: ${JSON.stringify(ribbon38)}`
      );
      if (lang === "vi") {
        assert(ribbon38.label === "Ảnh thành scan", `Suite 38 [vi]: ribbon label=${ribbon38.label}`);
      } else {
        assert(ribbon38.label === "Photos to Scan", `Suite 38 [en]: ribbon label=${ribbon38.label}`);
        assert(!VI_RE_38.test(ribbon38.barText), `Suite 38 [en]: VI leak in Pages ribbon: ${ribbon38.barText}`);
      }

      // Click Pages ribbon button -> opens empty PhotoScanModal -> Cancel closes directly (no confirm)
      await evalJs(`document.querySelector('[data-tool="page-photo-scan"]')?.click()`);
      assert(await waitForCond(`!!document.querySelector('[data-tool="photoscan-modal"]')`, 1500, 25), `Suite 38 [${lang}]: Modal did not open from Pages ribbon`);
      assert(await evalJs(`!!document.querySelector('[data-tool="photoscan-pick"]') && !!document.querySelector('[data-tool="photoscan-create"]')?.disabled`), `Suite 38 [${lang}]: Empty state broken`);
      await evalJs(`document.querySelector('[data-tool="photoscan-cancel"]')?.click()`);
      assert(await waitForCond(`!document.querySelector('[data-tool="photoscan-modal"]')`, 1000, 25), `Suite 38 [${lang}]: Empty modal did not close on Cancel`);

      // 2. Entry point #2: File -> Create card after Merge PDF
      await evalJs(`document.querySelector('[data-tool="file-tab"]')?.click()`);
      await sleep(70);
      await evalJs(`document.querySelector('[data-tool="backstage-create"]')?.click()`);
      await sleep(70);
      const createCard = await evalJs(`(() => {
        const card = document.querySelector('[data-tool="backstage-create-photo-scan"]');
        return { exists: !!card, text: card?.innerText?.trim() || '' };
      })()`);
      assert(createCard.exists, `Suite 38 [${lang}]: Create -> Photos to Scan card missing`);
      if (lang === "en") assert(!VI_RE_38.test(createCard.text), `Suite 38 [en]: VI leak in Create card: ${createCard.text}`);

      // Drop image while FileBackstage dialog is open -> must NOT open modal on top, shows toast
      await evalJs(`window.__E2E_EMIT__("tauri://drag-drop", { paths: ["C:\\\\Temp\\\\blocked.jpg"], position: { x: 400, y: 400 } })`);
      await sleep(100);
      const blockedDrop = await evalJs(`({
        modalOpen: !!document.querySelector('[data-tool="photoscan-modal"]'),
        toast: document.querySelector('.toast')?.textContent?.trim() || '',
      })`);
      const expBlockedToast = lang === "vi" ? "Đóng hộp thoại đang mở rồi thả ảnh lại." : "Close the open dialog, then drop the photos again.";
      assert(!blockedDrop.modalOpen && blockedDrop.toast === expBlockedToast, `Suite 38 [${lang}]: Drop while backstage open failed: ${JSON.stringify(blockedDrop)}`);

      // Click Create card -> opens PhotoScanModal -> close
      await evalJs(`document.querySelector('[data-tool="backstage-create-photo-scan"]')?.click()`);
      assert(await waitForCond(`!!document.querySelector('[data-tool="photoscan-modal"]')`, 1500, 25), `Suite 38 [${lang}]: Modal did not open from Create`);
      await evalJs(`document.querySelector('[data-tool="photoscan-cancel"]')?.click()`);
      assert(await waitForCond(`!document.querySelector('[data-tool="photoscan-modal"]')`, 1000, 25), `Suite 38 [${lang}]: Modal did not close`);

      // 3. Entry point #3: Drop unsupported file -> updated toast; then drop mixed PDF + photos
      await evalJs(`window.__E2E_EMIT__("tauri://drag-drop", { paths: ["C:\\\\Temp\\\\notes.txt"], position: { x: 400, y: 400 } })`);
      await sleep(100);
      const badDropToast = await evalJs(`document.querySelector('.toast')?.textContent?.trim() || ''`);
      const expBadToast = lang === "vi" ? "Chỉ mở được tệp PDF, Markdown và ảnh." : "Only PDF, Markdown and image files can be opened.";
      assert(badDropToast === expBadToast, `Suite 38 [${lang}]: Unsupported drop toast mismatch: ${badDropToast}`);

      await evalJs(`window.__E2E_PHOTO_ANALYZE__ = {
        "C:\\\\Temp\\\\doc1.jpg": { width_px: 1200, height_px: 1600, quad: [[0.12, 0.12], [0.88, 0.12], [0.88, 0.88], [0.12, 0.88]], confident: false },
        "C:\\\\Temp\\\\doc2.jpg": { width_px: 1200, height_px: 1600, quad: [[0.08, 0.08], [0.92, 0.08], [0.92, 0.92], [0.08, 0.92]], confident: true },
        "C:\\\\Temp\\\\doc3_broken.jpg": { fail: true },
        "C:\\\\Temp\\\\doc4.jpg": { width_px: 1600, height_px: 1200, quad: [[0.15, 0.08], [0.85, 0.08], [0.85, 0.92], [0.15, 0.92]], confident: false },
        "C:\\\\Temp\\\\doc_slow.jpg": { width_px: 1600, height_px: 1200, quad: [[0.15, 0.08], [0.85, 0.08], [0.85, 0.92], [0.15, 0.92]], confident: true }
      };`);
      await evalJs(`window.__E2E_CALLS__ = []`);
      await evalJs(`window.__E2E_EMIT__("tauri://drag-drop", { paths: ["C:\\\\Temp\\\\MixedDrop.pdf", "C:\\\\Temp\\\\doc1.jpg", "C:\\\\Temp\\\\doc2.jpg"], position: { x: 400, y: 400 } })`);
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="photoscan-modal"]') && document.querySelectorAll('[data-tool="photoscan-item"][data-status="ready"]').length === 2`, 2500, 30),
        `Suite 38 [${lang}]: Mixed drop did not open modal with 2 ready photos`
      );
      assert(
        await waitForCond(`document.querySelectorAll('.doc-tab').length === 1 && document.querySelector('.doc-tab')?.textContent?.includes('MixedDrop.pdf')`, 2000, 30),
        `Suite 38 [${lang}]: Mixed drop did not open MixedDrop.pdf tab`
      );

      // Drop a 3rd broken image while modal is open -> appended, shows error, excluded from page count
      await evalJs(`window.__E2E_EMIT__("tauri://drag-drop", { paths: ["C:\\\\Temp\\\\doc3_broken.jpg"], position: { x: 400, y: 400 } })`);
      assert(
        await waitForCond(`document.querySelectorAll('[data-tool="photoscan-item"][data-status="error"]').length === 1`, 2000, 30),
        `Suite 38 [${lang}]: Dropped broken photo did not show error state`
      );
      const listState1 = await evalJs(`({
        totalItems: document.querySelectorAll('[data-tool="photoscan-item"]').length,
        pageBadges: Array.from(document.querySelectorAll('[data-tool="photoscan-pageno"]')).map(el => el.textContent.trim()),
        checkBadges: Array.from(document.querySelectorAll('[data-tool="photoscan-check-badge"]')).map(el => el.textContent.trim()),
        reminder: document.querySelector('[data-tool="photoscan-check-reminder"]')?.textContent?.trim() || '',
        createText: document.querySelector('[data-tool="photoscan-create"]')?.textContent?.trim() || '',
        createDisabled: !!document.querySelector('[data-tool="photoscan-create"]')?.disabled,
        modalText: document.querySelector('[data-tool="photoscan-modal"]')?.innerText || '',
      })`);
      assert(
        listState1.totalItems === 3 &&
          JSON.stringify(listState1.pageBadges) === '["1","2"]' &&
          listState1.checkBadges.length === 1 &&
          !listState1.createDisabled,
        `Suite 38 [${lang}]: List/check-badge/count mismatch: ${JSON.stringify(listState1)}`
      );
      if (lang === "vi") {
        assert(listState1.checkBadges[0] === "Xem lại góc", `Suite 38 [vi]: checkBadge=${listState1.checkBadges[0]}`);
        assert(listState1.reminder === "Có\u00A01 ảnh nên xem lại góc.", `Suite 38 [vi]: reminder=${listState1.reminder}`);
        assert(listState1.createText === "Tạo PDF\u00A02 trang", `Suite 38 [vi]: createText=${listState1.createText}`);
      } else {
        assert(listState1.checkBadges[0] === "Check corners", `Suite 38 [en]: checkBadge=${listState1.checkBadges[0]}`);
        assert(listState1.reminder === "1 photo needs a corner check.", `Suite 38 [en]: reminder=${listState1.reminder}`);
        assert(listState1.createText === "Create\u00A02-page PDF", `Suite 38 [en]: createText=${listState1.createText}`);
        assert(!VI_RE_38.test(listState1.modalText), `Suite 38 [en]: VI leak in PhotoScanModal: ${listState1.modalText}`);
      }

      // 4. Reorder with Alt+ArrowDown and delete broken item
      await evalJs(`document.querySelector('[data-tool="photoscan-item"][data-index="0"]')?.focus()`);
      await sleep(40);
      await keyPress("ArrowDown", "ArrowDown", 1 /* Alt */);
      await sleep(80);
      const orderAfterAlt = await evalJs(`Array.from(document.querySelectorAll('[data-tool="photoscan-item"] .photoscan-row-name')).map(el => el.textContent.trim())`);
      assert(
        orderAfterAlt[0] === "doc2.jpg" && orderAfterAlt[1] === "doc1.jpg",
        `Suite 38 [${lang}]: Alt+ArrowDown did not reorder items: ${JSON.stringify(orderAfterAlt)}`
      );
      // Remove broken item (index 2)
      await evalJs(`document.querySelector('[data-tool="photoscan-item"][data-index="2"] [data-tool="photoscan-remove"]')?.click()`);
      await sleep(60);
      assert(
        (await evalJs(`document.querySelectorAll('[data-tool="photoscan-item"]').length`)) === 2,
        `Suite 38 [${lang}]: Remove button did not delete broken item`
      );

      // 4b. Pointer-drag reorder (DOWN & UP), Esc cancel during drag, compact row height, & clickable reminder jump
      await evalJs(`window.__E2E_EMIT__("tauri://drag-drop", { paths: ["C:\\\\Temp\\\\doc4.jpg"], position: { x: 400, y: 400 } })`);
      assert(
        await waitForCond(`document.querySelectorAll('[data-tool="photoscan-item"][data-status="ready"]').length === 3`, 2000, 30),
        `Suite 38 [${lang}]: doc4.jpg did not reach ready state`
      );
      // Verify no HTML5 draggable attribute on list rows and compact height (52-56px target)
      const rowMetrics38 = await evalJs(`(() => {
        const rows = Array.from(document.querySelectorAll('[data-tool="photoscan-item"]'));
        return {
          anyHtml5Draggable: rows.some(r => r.getAttribute('draggable') === 'true'),
          heights: rows.map(r => Math.round(r.getBoundingClientRect().height)),
          reminderTag: document.querySelector('[data-tool="photoscan-check-reminder"]')?.tagName || '',
        };
      })()`);
      assert(
        !rowMetrics38.anyHtml5Draggable,
        `Suite 38 [${lang}]: List rows must not use HTML5 draggable: ${JSON.stringify(rowMetrics38)}`
      );
      assert(
        rowMetrics38.heights.every((h) => h >= 48 && h <= 58),
        `Suite 38 [${lang}]: List row heights out of compact 52-56px range: ${JSON.stringify(rowMetrics38.heights)}`
      );
      assert(
        rowMetrics38.reminderTag === "BUTTON",
        `Suite 38 [${lang}]: Check-corners reminder must be a clickable <button>: ${rowMetrics38.reminderTag}`
      );

      // Order right now is [doc2.jpg (ok), doc1.jpg (unreviewed), doc4.jpg (unreviewed)]
      // Click reminder from index 0 (doc2.jpg) -> jumps to doc1.jpg -> click again -> doc4.jpg -> click again -> wraps to doc1.jpg
      await evalJs(`document.querySelector('[data-tool="photoscan-item"][data-index="0"]')?.click()`);
      await sleep(40);
      await evalJs(`document.querySelector('[data-tool="photoscan-check-reminder"]')?.click()`);
      await sleep(40);
      const jump1 = await evalJs(`document.querySelector('[data-tool="photoscan-item"].active .photoscan-row-name')?.textContent?.trim()`);
      assert(jump1 === "doc1.jpg", `Suite 38 [${lang}]: First reminder click expected doc1.jpg, got ${jump1}`);
      await evalJs(`document.querySelector('[data-tool="photoscan-check-reminder"]')?.click()`);
      await sleep(40);
      const jump2 = await evalJs(`document.querySelector('[data-tool="photoscan-item"].active .photoscan-row-name')?.textContent?.trim()`);
      assert(jump2 === "doc4.jpg", `Suite 38 [${lang}]: Second reminder click expected doc4.jpg, got ${jump2}`);
      await evalJs(`document.querySelector('[data-tool="photoscan-check-reminder"]')?.click()`);
      await sleep(40);
      const jump3 = await evalJs(`document.querySelector('[data-tool="photoscan-item"].active .photoscan-row-name')?.textContent?.trim()`);
      assert(jump3 === "doc1.jpg", `Suite 38 [${lang}]: Wrap-around reminder click expected doc1.jpg, got ${jump3}`);

      // Real mouse pointer drag DOWN: drag index 0 (doc2.jpg) to bottom half of index 2 (doc4.jpg)
      const rowRectsDown = await evalJs(`Array.from(document.querySelectorAll('[data-tool="photoscan-item"]')).map(el => { const r = el.getBoundingClientRect(); return { cx: r.left + r.width / 2, top: r.top, bottom: r.bottom, cy: r.top + r.height / 2 }; })`);
      await mouseMove(rowRectsDown[0].cx, rowRectsDown[0].cy, 0);
      await mouseDown(rowRectsDown[0].cx, rowRectsDown[0].cy);
      await mouseMove(rowRectsDown[2].cx, rowRectsDown[2].bottom - 4, 1);
      await sleep(50);
      const downEdge = await evalJs(`document.querySelector('[data-tool="photoscan-item"][data-index="2"]')?.getAttribute('data-drop-edge')`);
      assert(downEdge === "after", `Suite 38 [${lang}]: Expected drop-after indicator on index 2 while dragging down, got ${downEdge}`);
      await mouseUp(rowRectsDown[2].cx, rowRectsDown[2].bottom - 4);
      await sleep(60);
      const orderAfterDown = await evalJs(`Array.from(document.querySelectorAll('[data-tool="photoscan-item"] .photoscan-row-name')).map(el => el.textContent.trim())`);
      assert(
        JSON.stringify(orderAfterDown) === '["doc1.jpg","doc4.jpg","doc2.jpg"]',
        `Suite 38 [${lang}]: Pointer drag down produced wrong order: ${JSON.stringify(orderAfterDown)}`
      );

      // Real mouse pointer drag UP: drag index 2 (doc2.jpg) to top half of index 0 (doc1.jpg)
      const rowRectsUp = await evalJs(`Array.from(document.querySelectorAll('[data-tool="photoscan-item"]')).map(el => { const r = el.getBoundingClientRect(); return { cx: r.left + r.width / 2, top: r.top, bottom: r.bottom, cy: r.top + r.height / 2 }; })`);
      await mouseMove(rowRectsUp[2].cx, rowRectsUp[2].cy, 0);
      await mouseDown(rowRectsUp[2].cx, rowRectsUp[2].cy);
      await mouseMove(rowRectsUp[0].cx, rowRectsUp[0].top + 4, 1);
      await sleep(50);
      const upEdge = await evalJs(`document.querySelector('[data-tool="photoscan-item"][data-index="0"]')?.getAttribute('data-drop-edge')`);
      assert(upEdge === "before", `Suite 38 [${lang}]: Expected drop-before indicator on index 0 while dragging up, got ${upEdge}`);
      await mouseUp(rowRectsUp[0].cx, rowRectsUp[0].top + 4);
      await sleep(60);
      const orderAfterUp = await evalJs(`Array.from(document.querySelectorAll('[data-tool="photoscan-item"] .photoscan-row-name')).map(el => el.textContent.trim())`);
      assert(
        JSON.stringify(orderAfterUp) === '["doc2.jpg","doc1.jpg","doc4.jpg"]',
        `Suite 38 [${lang}]: Pointer drag up produced wrong order: ${JSON.stringify(orderAfterUp)}`
      );

      // Esc during pointer drag cancels drag cleanly WITHOUT closing modal or opening discard confirm
      const rowRectsEsc = await evalJs(`Array.from(document.querySelectorAll('[data-tool="photoscan-item"]')).map(el => { const r = el.getBoundingClientRect(); return { cx: r.left + r.width / 2, top: r.top, bottom: r.bottom, cy: r.top + r.height / 2 }; })`);
      await mouseMove(rowRectsEsc[0].cx, rowRectsEsc[0].cy, 0);
      await mouseDown(rowRectsEsc[0].cx, rowRectsEsc[0].cy);
      await mouseMove(rowRectsEsc[2].cx, rowRectsEsc[2].bottom - 4, 1);
      await sleep(50);
      await keyPress("Escape", "Escape");
      await sleep(50);
      await mouseUp(rowRectsEsc[2].cx, rowRectsEsc[2].bottom - 4);
      await sleep(60);
      const escDragState = await evalJs(`({
        modalOpen: !!document.querySelector('[data-tool="photoscan-modal"]'),
        discardOpen: !!document.querySelector('[data-tool="photoscan-discard-confirm"]'),
        anyDropEdge: !!document.querySelector('[data-drop-edge]'),
        order: Array.from(document.querySelectorAll('[data-tool="photoscan-item"] .photoscan-row-name')).map(el => el.textContent.trim()),
      })`);
      assert(
        escDragState.modalOpen &&
          !escDragState.discardOpen &&
          !escDragState.anyDropEdge &&
          JSON.stringify(escDragState.order) === '["doc2.jpg","doc1.jpg","doc4.jpg"]',
        `Suite 38 [${lang}]: Esc during pointer drag did not cancel cleanly: ${JSON.stringify(escDragState)}`
      );

      // 4c. Slow 1600px display load + immediate rotate (must NOT get stuck at 120px thumb),
      //     result sheet aspect ratio matches preview naturalWidth/naturalHeight, & preview error clears busy badge
      await evalJs(`window.__E2E_HOLD_PHOTO_DISPLAY__ = true; window.__E2E_PHOTO_DISPLAY_WAITERS__ = [];`);
      await evalJs(`window.__E2E_EMIT__("tauri://drag-drop", { paths: ["C:\\\\Temp\\\\doc_slow.jpg"], position: { x: 400, y: 400 } })`);
      assert(
        await waitForCond(`document.querySelectorAll('[data-tool="photoscan-item"][data-status="ready"]').length === 4`, 2000, 30),
        `Suite 38 [${lang}]: doc_slow.jpg did not reach ready state`
      );
      await evalJs(`document.querySelector('[data-tool="photoscan-item"][data-index="3"]')?.click()`);
      assert(
        await waitForCond(`window.__E2E_PHOTO_DISPLAY_WAITERS__.length > 0 && document.querySelector('[data-tool="photoscan-photo-box"] img')?.naturalWidth === 120`, 2000, 25),
        `Suite 38 [${lang}]: doc_slow.jpg did not start held 1600px load over 120px thumb`
      );
      // Rotate immediately while 1600px display JPEG is still in flight
      await evalJs(`document.querySelector('[data-tool="photoscan-rotate-right"]')?.click()`);
      await sleep(60);
      await evalJs(`window.__E2E_HOLD_PHOTO_DISPLAY__ = false; window.__E2E_RELEASE_PHOTO_DISPLAY__();`);
      assert(
        await waitForCond(`document.querySelector('[data-tool="photoscan-photo-box"] img')?.naturalWidth === 320`, 2000, 25),
        `Suite 38 [${lang}]: Photo stayed stuck on 120px thumbnail after rotating during 1600px load`
      );

      // Rotate back to 0 (raw photo is 1600x1200 landscape, preview PNG is 200x320 portrait) -> result sheet must match 200/320 with zero side bars
      await evalJs(`document.querySelector('[data-tool="photoscan-rotate-left"]')?.click()`);
      assert(
        await waitForCond(`(() => { const img = document.querySelector('[data-tool="photoscan-result-sheet"] img'); return !!img && img.complete && img.naturalWidth === 200 && img.naturalHeight === 320 && !document.querySelector('[data-tool="photoscan-preview-busy"]'); })()`, 2500, 30),
        `Suite 38 [${lang}]: Preview image 200x320 did not load cleanly`
      );
      const aspectCheck = await evalJs(`(() => {
        const sheet = document.querySelector('[data-tool="photoscan-result-sheet"]').getBoundingClientRect();
        const img = document.querySelector('[data-tool="photoscan-result-sheet"] img').getBoundingClientRect();
        return { sheetW: sheet.width, sheetH: sheet.height, imgW: img.width, imgH: img.height, ratio: sheet.width / sheet.height };
      })()`);
      assert(
        Math.abs(aspectCheck.ratio - 200 / 320) < 0.04 &&
          Math.abs(aspectCheck.imgW - aspectCheck.sheetW) <= 2 &&
          Math.abs(aspectCheck.imgH - aspectCheck.sheetH) <= 2,
        `Suite 38 [${lang}]: Result sheet aspect ratio did not match preview 200x320: ${JSON.stringify(aspectCheck)}`
      );

      // Preview failure -> busy badge must turn off, old image replaced by photoScanReadError, and rotating retries cleanly
      await evalJs(`window.__E2E_PHOTO_PREVIEW_FAIL__ = true;`);
      await evalJs(`document.querySelector('[data-tool="photoscan-rotate-right"]')?.click()`);
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="photoscan-preview-error"]') && !document.querySelector('[data-tool="photoscan-preview-busy"]')`, 2000, 30),
        `Suite 38 [${lang}]: Preview failure stayed stuck on busy or did not show error`
      );
      const prevErrState = await evalJs(`({
        errText: document.querySelector('[data-tool="photoscan-preview-error"]')?.textContent?.trim() || '',
        hasOldImg: !!document.querySelector('[data-tool="photoscan-result-sheet"] img'),
      })`);
      const expPrevErr = lang === "vi" ? "Không đọc được ảnh này." : "This photo could not be read.";
      assert(
        prevErrState.errText === expPrevErr && !prevErrState.hasOldImg,
        `Suite 38 [${lang}]: Preview error mismatch: ${JSON.stringify(prevErrState)}`
      );
      await evalJs(`window.__E2E_PHOTO_PREVIEW_FAIL__ = false;`);
      await evalJs(`document.querySelector('[data-tool="photoscan-rotate-left"]')?.click()`);
      assert(
        await waitForCond(`!document.querySelector('[data-tool="photoscan-preview-error"]') && !!document.querySelector('[data-tool="photoscan-result-sheet"] img')`, 2000, 30),
        `Suite 38 [${lang}]: Rotating after preview error did not retry and recover`
      );

      // Remove temporary doc_slow.jpg (index 3) and doc4.jpg (index 2) so remaining steps operate on [doc2.jpg, doc1.jpg]
      await evalJs(`document.querySelector('[data-tool="photoscan-item"][data-index="3"] [data-tool="photoscan-remove"]')?.click()`);
      await sleep(50);
      await evalJs(`document.querySelector('[data-tool="photoscan-item"][data-index="2"] [data-tool="photoscan-remove"]')?.click()`);
      await sleep(50);
      assert(
        (await evalJs(`document.querySelectorAll('[data-tool="photoscan-item"]').length`)) === 2,
        `Suite 38 [${lang}]: Cleanup of temporary doc4/doc_slow failed`
      );

      // Select doc1.jpg (index 1, which has confident=false)
      await evalJs(`document.querySelector('[data-tool="photoscan-item"][data-index="1"]')?.click()`);
      await sleep(320);

      // 5. Mouse drag corner 0: magnifier appears opposite corner, dragging out to backdrop does NOT close modal,
      //    check-corners badge clears, and preview_photo_scan receives updated quad!
      const geom38 = await evalJs(`(() => {
        const box = document.querySelector('[data-tool="photoscan-photo-box"]').getBoundingClientRect();
        const c0 = document.querySelector('[data-tool="photoscan-corner-0"]').getBoundingClientRect();
        const c2 = document.querySelector('[data-tool="photoscan-corner-2"]').getBoundingClientRect();
        return {
          box: { left: box.left, top: box.top, w: box.width, h: box.height },
          c0: { x: c0.left + c0.width / 2, y: c0.top + c0.height / 2, w: c0.width, h: c0.height },
          c2: { x: c2.left + c2.width / 2, y: c2.top + c2.height / 2 },
        };
      })()`);
      assert(geom38.c0.w >= 24 && geom38.c0.h >= 24, `Suite 38 [${lang}]: Corner handle smaller than 24px: ${JSON.stringify(geom38.c0)}`);

      await evalJs(`window.__E2E_CALLS__ = []`);
      await mouseMove(geom38.c0.x, geom38.c0.y, 0);
      await mouseDown(geom38.c0.x, geom38.c0.y);
      await mouseMove(geom38.c0.x + 24, geom38.c0.y + 20, 1);
      await sleep(60);
      const magState = await evalJs(`({
        exists: !!document.querySelector('[data-tool="photoscan-magnifier"]'),
        pos: document.querySelector('[data-tool="photoscan-magnifier"]')?.getAttribute('data-pos'),
      })`);
      assert(magState.exists && magState.pos === "bottom-right", `Suite 38 [${lang}]: Magnifier missing or covering corner 0: ${JSON.stringify(magState)}`);

      // Drag cursor outside the modal card onto the backdrop and release -> modal MUST stay open
      await mouseMove(10, 10, 1);
      await mouseUp(10, 10);
      await sleep(360);
      assert(await evalJs(`!!document.querySelector('[data-tool="photoscan-modal"]')`), `Suite 38 [${lang}]: Releasing corner drag outside modal closed the modal`);
      assert(
        (await evalJs(`document.querySelectorAll('[data-tool="photoscan-check-badge"]').length`)) === 0 &&
          !(await evalJs(`!!document.querySelector('[data-tool="photoscan-check-reminder"]')`)),
        `Suite 38 [${lang}]: Check corners badge/reminder did not disappear after editing quad`
      );
      const dragPreviewCall = await evalJs(`[...window.__E2E_CALLS__].reverse().find(c => c.cmd === 'preview_photo_scan')`);
      assert(
        dragPreviewCall && dragPreviewCall.args?.item?.quad?.[0]?.[0] >= 0 && dragPreviewCall.args?.item?.quad?.[0]?.[1] >= 0,
        `Suite 38 [${lang}]: preview_photo_scan not invoked with clamped quad after drag: ${JSON.stringify(dragPreviewCall)}`
      );

      // 6. Self-intersection guard: drag corner 0 past corner 2 (BR) -> quad must stay valid & non-self-intersecting
      await evalJs(`window.__E2E_CALLS__ = []`);
      const c0Now = await evalJs(`(() => { const r = document.querySelector('[data-tool="photoscan-corner-0"]').getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
      await mouseMove(c0Now.x, c0Now.y, 0);
      await mouseDown(c0Now.x, c0Now.y);
      await mouseMove(geom38.c2.x + 25, geom38.c2.y + 25, 1);
      await mouseUp(geom38.c2.x + 25, geom38.c2.y + 25);
      await sleep(340);
      const safeQuadCall = await evalJs(`[...window.__E2E_CALLS__].reverse().find(c => c.cmd === 'preview_photo_scan')`);
      const q = safeQuadCall?.args?.item?.quad;
      assert(
        q && q[0][0] < q[2][0] && q[0][1] < q[2][1] && q[0][0] < q[1][0] && q[0][1] < q[3][1],
        `Suite 38 [${lang}]: Self-intersection guard failed: ${JSON.stringify(q)}`
      );

      // 7. Keyboard nudge on corner 1 (Tab/focus + Shift+ArrowLeft) sends updated quad
      await evalJs(`document.querySelector('[data-tool="photoscan-whole"]')?.click()`);
      await sleep(320);
      await evalJs(`window.__E2E_CALLS__ = []`);
      await evalJs(`document.querySelector('[data-tool="photoscan-corner-1"]')?.focus()`);
      await sleep(40);
      await keyPress("ArrowLeft", "ArrowLeft", 8 /* Shift */);
      await sleep(340);
      const keyPreviewCall = await evalJs(`[...window.__E2E_CALLS__].reverse().find(c => c.cmd === 'preview_photo_scan')`);
      assert(
        keyPreviewCall && keyPreviewCall.args?.item?.quad?.[1]?.[0] < 0.99 && keyPreviewCall.args?.item?.quad?.[1]?.[0] > 0.90,
        `Suite 38 [${lang}]: Shift+ArrowLeft on corner 1 did not send shifted quad: ${JSON.stringify(keyPreviewCall)}`
      );

      // 8. Switch page style Scan <-> Photo
      await evalJs(`window.__E2E_CALLS__ = []`);
      await evalJs(`document.querySelector('[data-tool="photoscan-style-photo"]')?.click()`);
      await sleep(340);
      const photoStyleState = await evalJs(`({
        keepColorVisible: !!document.querySelector('[data-tool="photoscan-keep-color"]'),
        weightVisible: !!document.querySelector('[data-tool="photoscan-weight"]'),
        call: [...window.__E2E_CALLS__].reverse().find(c => c.cmd === 'preview_photo_scan'),
      })`);
      assert(
        !photoStyleState.keepColorVisible &&
          !photoStyleState.weightVisible &&
          photoStyleState.call?.args?.opts?.style === "photo",
        `Suite 38 [${lang}]: Photo style toggle failed: ${JSON.stringify(photoStyleState)}`
      );
      await evalJs(`document.querySelector('[data-tool="photoscan-style-scan"]')?.click()`);
      await sleep(80);
      assert(await evalJs(`!!document.querySelector('[data-tool="photoscan-keep-color"]')`), `Suite 38 [${lang}]: Scan style did not restore keep-color`);

      // 9. Progress + Cancel while creating -> invokes cancel_photos_to_scan_pdf, keeps modal & items open
      await evalJs(`window.__E2E_PHOTO_CREATE_HOLD__ = true; window.__E2E_CALLS__ = []`);
      await evalJs(`document.querySelector('[data-tool="photoscan-create"]')?.click()`);
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="photoscan-progress"]')`, 1500, 25),
        `Suite 38 [${lang}]: Progress bar did not appear during create`
      );
      const progText = await evalJs(`document.querySelector('[data-tool="photoscan-progress"]')?.textContent?.trim() || ''`);
      const expProg = lang === "vi" ? "Đang xử lý ảnh\u00A01/2…" : "Processing photo\u00A01 of\u00A02…";
      assert(progText === expProg, `Suite 38 [${lang}]: Progress text mismatch: ${progText}`);
      await evalJs(`document.querySelector('[data-tool="photoscan-cancel"]')?.click()`);
      assert(
        await waitForCond(`!document.querySelector('[data-tool="photoscan-progress"]') && !!document.querySelector('[data-tool="photoscan-modal"]')`, 1500, 25),
        `Suite 38 [${lang}]: Cancel during create did not stop cleanly`
      );
      assert(
        await evalJs(`window.__E2E_CALLS__.some(c => c.cmd === 'cancel_photos_to_scan_pdf') && document.querySelectorAll('[data-tool="photoscan-item"]').length === 2`),
        `Suite 38 [${lang}]: Cancel did not call cancel_photos_to_scan_pdf or lost items`
      );

      // 10. Error on one photo during create -> mentions filename, keeps items intact
      await evalJs(`window.__E2E_PHOTO_CREATE_HOLD__ = false; window.__E2E_PHOTO_CREATE_FAIL__ = "doc2.jpg: file not found";`);
      await evalJs(`document.querySelector('[data-tool="photoscan-create"]')?.click()`);
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="photoscan-error"]')`, 1500, 25),
        `Suite 38 [${lang}]: Create failure did not show error banner`
      );
      const errText = await evalJs(`document.querySelector('[data-tool="photoscan-error"]')?.textContent?.trim() || ''`);
      assert(
        errText.includes("doc2.jpg") && (await evalJs(`document.querySelectorAll('[data-tool="photoscan-item"]').length`)) === 2,
        `Suite 38 [${lang}]: Create failure must include filename and keep items: ${errText}`
      );

      // 11. Discard confirmation on close (Cancel -> Stay keeps modal; then Create succeeds -> opens unsaved dirty tab)
      await evalJs(`document.querySelector('[data-tool="photoscan-cancel"]')?.click()`);
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="photoscan-discard-confirm"]')`, 1000, 25),
        `Suite 38 [${lang}]: Discard confirm dialog did not appear`
      );
      const confirmText = await evalJs(`document.querySelector('[data-tool="photoscan-discard-confirm"]')?.innerText || ''`);
      if (lang === "vi") {
        assert(confirmText.includes("Bỏ các ảnh đang chỉnh?"), `Suite 38 [vi]: confirmText=${confirmText}`);
      } else {
        assert(confirmText.includes("Discard these photos?") && !VI_RE_38.test(confirmText), `Suite 38 [en]: confirmText=${confirmText}`);
      }
      await evalJs(`document.querySelector('[data-tool="photoscan-discard-stay"]')?.click()`);
      assert(
        await waitForCond(`!document.querySelector('[data-tool="photoscan-discard-confirm"]') && !!document.querySelector('[data-tool="photoscan-modal"]')`, 1000, 25),
        `Suite 38 [${lang}]: Stay button did not keep modal open`
      );

      // Now finish Create -> modal closes, new unsaved dirty tab opens with toast
      await evalJs(`document.querySelector('[data-tool="photoscan-create"]')?.click()`);
      assert(
        await waitForCond(`!document.querySelector('[data-tool="photoscan-modal"]') && document.querySelector('.doc-tab.active')?.textContent?.includes('Scan 2026-12-25.pdf')`, 2500, 30),
        `Suite 38 [${lang}]: Successful create did not open Scan PDF tab`
      );
      const createdCheck = await evalJs(`({
        tabText: document.querySelector('.doc-tab.active')?.textContent?.trim() || '',
        toast: document.querySelector('.toast')?.textContent?.trim() || '',
      })`);
      const expDoneToast = lang === "vi" ? "Đã tạo PDF\u00A02 trang từ ảnh" : "Created a\u00A02-page PDF from photos";
      assert(
        createdCheck.tabText.includes("*") && createdCheck.toast === expDoneToast,
        `Suite 38 [${lang}]: Created tab must be dirty with toast: ${JSON.stringify(createdCheck)}`
      );

      // 12. Drop 2 photos -> Esc triggers discard confirm -> Discard closes modal cleanly
      await evalJs(`window.__E2E_EMIT__("tauri://drag-drop", { paths: ["C:\\\\Temp\\\\doc1.jpg", "C:\\\\Temp\\\\doc2.jpg"], position: { x: 400, y: 400 } })`);
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="photoscan-modal"]') && document.querySelectorAll('[data-tool="photoscan-item"][data-status="ready"]').length === 2`, 2000, 30),
        `Suite 38 [${lang}]: Drop 2 photos for Esc-discard test did not open modal`
      );
      await keyPress("Escape", "Escape");
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="photoscan-discard-confirm"]')`, 1000, 25),
        `Suite 38 [${lang}]: Escape with 2 photos did not trigger discard confirm`
      );
      await evalJs(`document.querySelector('[data-tool="photoscan-discard-yes"]')?.click()`);
      assert(
        await waitForCond(`!document.querySelector('[data-tool="photoscan-modal"]')`, 1000, 25),
        `Suite 38 [${lang}]: Discard button did not close modal`
      );

      // Clean up open tabs for next language pass
      while ((await evalJs(`document.querySelectorAll('.doc-tab').length`)) > 0) {
        await evalJs(`document.querySelector('.doc-tab-close')?.click()`);
        await sleep(70);
        if (await evalJs(`!!document.querySelector('[data-tool="confirm-discard"]')`)) {
          await evalJs(`document.querySelector('[data-tool="confirm-discard"]')?.click()`);
          await sleep(70);
        }
      }
    }

    await send("Emulation.setDeviceMetricsOverride", { width: 1360, height: 860, deviceScaleFactor: 1, mobile: false });
    assert(exceptions.length === 0, `Suite 38: Uncaught JS exceptions: ${JSON.stringify(exceptions)}`);
    console.log("SUITE 38 PASS: Photos to Scan Modal (3 Entry Points, Quad Drag & Keyboard, Self-Intersection, Style, Progress/Cancel/Error, Discard Confirm, 1366x768, VI/EN)");

    }
    if (await startPart("39-39")) {
    // =========================================================================
    // SUITE 39: Combine Pages Studio (VI & EN at 1366x768, 3 Entry Points, Picking,
    //           Pointer Drag & Esc, Reorder/Rotate/Delete, Drop File, Create, Error, Discard)
    // =========================================================================
    await send("Emulation.setDeviceMetricsOverride", { width: 1366, height: 768, deviceScaleFactor: 1, mobile: false });
    await sleep(80);
    const VI_RE_39 = /[àáảãạăằắẳẵặâầấẩẫậđèéẻẽẹêềếểễệìíỉĩịòóỏõọôồốổỗộơờớởỡợùúủũụưừứửữựỳýỷỹỵ]/i;


    for (const lang of ["vi", "en"]) {
      await closeAllTabs39();
      const targetLangText = lang === "vi" ? "VI" : "EN";
      const curLang39 = await evalJs(`document.querySelector('[data-tool="toggle-lang"]')?.textContent?.trim()`);
      if (curLang39 !== targetLangText) {
        await evalJs(`document.querySelector('[data-tool="toggle-lang"]')?.click()`);
        await sleep(90);
      }

      // 1. Pages ribbon at 1366x768: zero horizontal overflow, combine-pages immediately after merge, enabled with 0 tabs
      await evalJs(`document.querySelector('[data-ribbon-tab="document"]')?.click()`);
      await sleep(90);
      const ribbon39 = await evalJs(`(() => {
        const bar = document.querySelector('.ribbon-bar');
        const btns = Array.from(bar.querySelectorAll('.tool-btn[data-tool]'));
        const tools = btns.map(b => b.dataset.tool);
        const combineBtn = bar.querySelector('[data-tool="combine-pages"]');
        return {
          scrollW: bar.scrollWidth,
          clientW: bar.clientWidth,
          mergeIdx: tools.indexOf('merge'),
          combineIdx: tools.indexOf('combine-pages'),
          disabled: combineBtn?.disabled,
          label: combineBtn?.textContent?.trim() || '',
          tip: combineBtn?.getAttribute('title') || '',
          barText: bar.innerText || '',
        };
      })()`);
      assert(
        ribbon39.scrollW <= ribbon39.clientW + 1,
        `Suite 39 [${lang}]: Merge & Split ribbon overflows horizontally at 1366x768: ${JSON.stringify(ribbon39)}`
      );
      assert(
        ribbon39.combineIdx === ribbon39.mergeIdx + 1 && !ribbon39.disabled,
        `Suite 39 [${lang}]: combine-pages must sit right after merge and stay enabled: ${JSON.stringify(ribbon39)}`
      );
      assert(
        ribbon39.label === (lang === "vi" ? "Ghép trang" : "Combine Pages"),
        `Suite 39 [${lang}]: unexpected button label: ${ribbon39.label}`
      );
      assert(
        ribbon39.tip === (lang === "vi" ? "Nhặt trang từ các thẻ đang mở, ghép thành thẻ mới" : "Pick pages from open tabs into a new tab"),
        `Suite 39 [${lang}]: unexpected combine-pages tooltip: ${ribbon39.tip}`
      );
      if (lang === "en") {
        assert(!VI_RE_39.test(ribbon39.barText), `Suite 39 [en]: VI leak in Pages ribbon: ${ribbon39.barText}`);
      }

      // 2. Entry point 1 (Ribbon) with 0 open tabs -> empty left state + backdrop click does NOT close
      await evalJs(`document.querySelector('[data-tool="combine-pages"]')?.click()`);
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="combine-modal"]')`, 1500, 25),
        `Suite 39 [${lang}]: Ribbon button did not open combine_pages modal`
      );
      const emptyCheck = await evalJs(`({
        leftEmpty: document.querySelector('[data-tool="combine-left-empty"]')?.innerText?.trim() || '',
        rightEmpty: document.querySelector('[data-tool="combine-right-empty"]')?.innerText?.trim() || '',
        createDisabled: !!document.querySelector('[data-tool="combine-create"]')?.disabled,
      })`);
      assert(
        emptyCheck.createDisabled &&
        emptyCheck.leftEmpty.includes(lang === "vi" ? "Chưa có tệp PDF nào đang mở." : "No PDF files are open.") &&
        emptyCheck.rightEmpty.includes(lang === "vi" ? "Kéo trang từ bên trái sang đây" : "Drag pages here from the left"),
        `Suite 39 [${lang}]: Empty state mismatch: ${JSON.stringify(emptyCheck)}`
      );
      // Clicking outside the modal card must NOT close it
      await evalJs(`(() => {
        const bd = document.querySelector('[data-tool="combine-backdrop"]');
        bd.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, clientX: 5, clientY: 5 }));
      })()`);
      await sleep(80);
      assert(
        await evalJs(`!!document.querySelector('[data-tool="combine-modal"]')`),
        `Suite 39 [${lang}]: Clicking backdrop closed combine_pages modal`
      );
      await evalJs(`document.querySelector('[data-tool="combine-cancel"]')?.click()`);
      assert(
        await waitForCond(`!document.querySelector('[data-tool="combine-modal"]')`, 1000, 25),
        `Suite 39 [${lang}]: Cancel with 0 pages did not close modal`
      );

      // 3. Entry point 2 (File -> Create -> Combine Pages card right after Merge PDFs)
      await evalJs(`document.querySelector('[data-tool="file-tab"]')?.click()`);
      await sleep(80);
      await evalJs(`document.querySelector('[data-tool="backstage-create"]')?.click()`);
      await sleep(80);
      const createCard39 = await evalJs(`(() => {
        const cards = Array.from(document.querySelectorAll('.backstage-variant-card'));
        const idx = cards.findIndex(c => c.dataset.tool === 'backstage-create-combine-pages');
        const el = cards[idx];
        return { idx, exists: !!el, text: el?.innerText?.trim() || '' };
      })()`);
      assert(createCard39.exists && createCard39.idx >= 2, `Suite 39 [${lang}]: Create -> Combine Pages card missing: ${JSON.stringify(createCard39)}`);
      assert(
        createCard39.text.includes(
          lang === "vi"
            ? "Nhặt trang từ các thẻ đang mở thành một tệp mới."
            : "Pick pages from open tabs into a new file."
        ),
        `Suite 39 [${lang}]: Create -> Combine Pages description mismatch: ${createCard39.text}`
      );
      if (lang === "en") assert(!VI_RE_39.test(createCard39.text), `Suite 39 [en]: VI leak in Create card: ${createCard39.text}`);
      await evalJs(`document.querySelector('[data-tool="backstage-create-combine-pages"]')?.click()`);
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="combine-modal"]')`, 1500, 25),
        `Suite 39 [${lang}]: File -> Create card did not open combine_pages modal`
      );
      await evalJs(`document.querySelector('[data-tool="combine-cancel"]')?.click()`);
      await waitForCond(`!document.querySelector('[data-tool="combine-modal"]')`, 1000, 25);

      // 4. Open 2 PDF tabs + 1 Markdown tab, then use Entry point 3 (Tab context menu on 2nd PDF tab)
      await evalJs(`window.dispatchEvent(new CustomEvent('rustpdf:open-external-files', { detail: ['C:\\\\Temp\\\\alpha_doc.pdf', 'C:\\\\Temp\\\\beta_doc.pdf', 'C:\\\\Temp\\\\readme_notes.md'] }))`);
      assert(
        await waitForCond(`document.querySelectorAll('.doc-tab').length === 3`, 2000, 30),
        `Suite 39 [${lang}]: Expected 3 open tabs (2 PDF + 1 MD)`
      );
      const tabIds = await evalJs(`Array.from(document.querySelectorAll('.doc-tab')).map(el => ({ id: el.dataset.docId, text: el.textContent.trim() }))`);
      const docAId = tabIds.find(x => x.text.includes('alpha_doc.pdf')).id;
      const docBId = tabIds.find(x => x.text.includes('beta_doc.pdf')).id;
      const mdTabId = tabIds.find(x => x.text.includes('readme_notes.md')).id;

      // Right-clicking Markdown tab must NOT show ctx-combine-pages
      await evalJs(`(() => {
        const el = document.querySelector('[data-tool="doc-tab"][data-doc-id="' + ${JSON.stringify(mdTabId)} + '"]');
        const r = el.getBoundingClientRect();
        el.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: r.left + 20, clientY: r.top + 10 }));
      })()`);
      await sleep(70);
      assert(
        await evalJs(`!!document.querySelector('.tab-context-menu') && !document.querySelector('[data-tool="ctx-combine-pages"]')`),
        `Suite 39 [${lang}]: Markdown tab context menu must not show Combine Pages`
      );
      await evalJs(`document.body.click()`);
      await sleep(50);

      // Right-clicking beta_doc.pdf near right edge: menu stays inside 1366x768 & opens with beta expanded, alpha collapsed, MD hidden
      await evalJs(`(() => {
        const el = document.querySelector('[data-tool="doc-tab"][data-doc-id="' + ${JSON.stringify(docBId)} + '"]');
        el.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 1350, clientY: 750 }));
      })()`);
      await sleep(80);
      const ctxInfo = await evalJs(`(() => {
        const menu = document.querySelector('.tab-context-menu');
        const r = menu ? menu.getBoundingClientRect() : null;
        const items = Array.from(menu ? menu.querySelectorAll('.tab-context-item') : []).map(b => b.dataset.tool);
        const btn = document.querySelector('[data-tool="ctx-combine-pages"]');
        return {
          exists: !!btn,
          text: btn?.textContent?.trim() || '',
          moveIdx: items.indexOf('ctx-move-new-window'),
          combineIdx: items.indexOf('ctx-combine-pages'),
          right: r ? r.right : 9999,
          bottom: r ? r.bottom : 9999,
        };
      })()`);
      assert(
        ctxInfo.exists &&
        ctxInfo.combineIdx === ctxInfo.moveIdx + 1 &&
        ctxInfo.right <= 1366 &&
        ctxInfo.bottom <= 768,
        `Suite 39 [${lang}]: Tab context menu placement/bounds failed: ${JSON.stringify(ctxInfo)}`
      );
      assert(
        ctxInfo.text === (lang === "vi" ? "Ghép trang với thẻ khác" : "Combine pages with other tabs"),
        `Suite 39 [${lang}]: Unexpected tab context text: ${ctxInfo.text}`
      );
      await evalJs(`document.querySelector('[data-tool="ctx-combine-pages"]')?.click()`);
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="combine-modal"]')`, 1500, 25),
        `Suite 39 [${lang}]: Context menu did not open Combine Pages modal`
      );
      const initGroups = await evalJs(`Array.from(document.querySelectorAll('[data-tool="combine-group"]')).map(g => ({
        docId: g.dataset.docId,
        expanded: g.querySelector('[data-tool="combine-group-toggle"]')?.getAttribute('aria-expanded') === 'true',
      }))`);
      assert(
        initGroups.length === 2 &&
        initGroups[0].docId === docAId && !initGroups[0].expanded &&
        initGroups[1].docId === docBId && initGroups[1].expanded,
        `Suite 39 [${lang}]: Expected only beta expanded and MD hidden: ${JSON.stringify(initGroups)}`
      );

      // 5. Double-click page 1 of beta -> adds ONCE (never twice!)
      await evalJs(`(() => {
        const card = document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(docBId)} + '"][data-page-index="0"]');
        card.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
        card.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
        card.dispatchEvent(new MouseEvent('dblclick', { bubbles: true, cancelable: true }));
      })()`);
      await sleep(80);
      assert(
        (await evalJs(`document.querySelectorAll('[data-tool="combine-out-card"]').length`)) === 1,
        `Suite 39 [${lang}]: Double-click must add exactly 1 page`
      );
      const badge1 = await evalJs(`document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(docBId)} + '"][data-page-index="0"] [data-tool="combine-picked-badge"]')?.dataset.pickedCount`);
      assert(badge1 === "1", `Suite 39 [${lang}]: Expected picked count 1 after dblclick, got ${badge1}`);

      // 6. Corner '+' button on page 3 (idx 2) and page 5 (idx 4) -> sequential order [B:0, B:2, B:4]
      await evalJs(`document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(docBId)} + '"][data-page-index="2"] [data-tool="combine-src-add"]')?.click()`);
      await sleep(60);
      await evalJs(`document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(docBId)} + '"][data-page-index="4"] [data-tool="combine-src-add"]')?.click()`);
      await sleep(60);
      // Pick page 1 of beta a second time -> badge shows "2"
      await evalJs(`document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(docBId)} + '"][data-page-index="0"] [data-tool="combine-src-add"]')?.click()`);
      await sleep(60);
      const badge2 = await evalJs(`(() => {
        const b = document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(docBId)} + '"][data-page-index="0"] [data-tool="combine-picked-badge"]');
        return { count: b?.dataset.pickedCount, text: b?.textContent?.trim() };
      })()`);
      assert(
        badge2.count === "2" && badge2.text === "2",
        `Suite 39 [${lang}]: Expected count badge "2" on repeated page, got ${JSON.stringify(badge2)}`
      );
      const outLabels4 = await evalJs(`Array.from(document.querySelectorAll('[data-tool="combine-out-card"] .combine-out-page')).map(el => el.textContent.trim())`);
      assert(
        JSON.stringify(outLabels4) === JSON.stringify(["· 1", "· 3", "· 5", "· 1"]),
        `Suite 39 [${lang}]: Consecutive picks out of order: ${JSON.stringify(outLabels4)}`
      );

      // 7. Expand alpha (both groups open), Shift-select range 1..3 (idx 0..2), click Add 3 pages
      //    Verify left column header keeps fixed height equal to right header (zero list jump when Add N pages appears/disappears)
      await evalJs(`document.querySelector('[data-tool="combine-group"][data-doc-id="' + ${JSON.stringify(docAId)} + '"] [data-tool="combine-group-toggle"]')?.click()`);
      await waitForCond(`!!document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(docAId)} + '"][data-page-index="2"]')`, 1000, 25);
      const headBeforeSel = await evalJs(`(() => {
        const lh = document.querySelector('[data-tool="combine-left-col"] .combine-col-head');
        const rh = document.querySelector('[data-tool="combine-right-col"] .combine-col-head');
        const ls = document.querySelector('[data-tool="combine-left-scroll"]');
        return {
          leftH: lh ? lh.getBoundingClientRect().height : -1,
          rightH: rh ? rh.getBoundingClientRect().height : -1,
          scrollTopY: ls ? ls.getBoundingClientRect().top : -1,
          leftTitle: lh?.querySelector('.combine-col-title')?.textContent?.trim() || '',
          hasBtn: !!document.querySelector('[data-tool="combine-add-selected"]'),
        };
      })()`);
      assert(
        !headBeforeSel.hasBtn &&
        headBeforeSel.leftH > 0 &&
        Math.abs(headBeforeSel.leftH - headBeforeSel.rightH) <= 0.5 &&
        headBeforeSel.leftTitle === (lang === "vi" ? "Các thẻ đang mở" : "Open tabs"),
        `Suite 39 [${lang}]: Left/right column header mismatch before selection: ${JSON.stringify(headBeforeSel)}`
      );
      await evalJs(`(() => {
        const c0 = document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(docAId)} + '"][data-page-index="0"]');
        const c2 = document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(docAId)} + '"][data-page-index="2"]');
        c0.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
        c2.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, shiftKey: true }));
      })()`);
      await sleep(60);
      const headWithSel = await evalJs(`(() => {
        const lh = document.querySelector('[data-tool="combine-left-col"] .combine-col-head');
        const rh = document.querySelector('[data-tool="combine-right-col"] .combine-col-head');
        const ls = document.querySelector('[data-tool="combine-left-scroll"]');
        const btn = document.querySelector('[data-tool="combine-add-selected"]');
        return {
          leftH: lh ? lh.getBoundingClientRect().height : -1,
          rightH: rh ? rh.getBoundingClientRect().height : -1,
          scrollTopY: ls ? ls.getBoundingClientRect().top : -1,
          btnText: btn?.textContent?.trim() || '',
          btnH: btn ? btn.getBoundingClientRect().height : -1,
        };
      })()`);
      assert(
        Math.abs(headWithSel.leftH - headBeforeSel.leftH) <= 0.5 &&
        Math.abs(headWithSel.leftH - headWithSel.rightH) <= 0.5 &&
        Math.abs(headWithSel.scrollTopY - headBeforeSel.scrollTopY) <= 0.5 &&
        headWithSel.btnH > 0 &&
        headWithSel.btnH < headWithSel.leftH,
        `Suite 39 [${lang}]: Left header jumped when Add N pages button appeared: before=${JSON.stringify(headBeforeSel)}, withSel=${JSON.stringify(headWithSel)}`
      );
      const addSelBtnText = headWithSel.btnText;
      assert(
        addSelBtnText === (lang === "vi" ? "Thêm 3 trang" : "Add 3 pages"),
        `Suite 39 [${lang}]: Add N pages button mismatch: ${addSelBtnText}`
      );
      await evalJs(`document.querySelector('[data-tool="combine-add-selected"]')?.click()`);
      await sleep(80);
      const headAfterSel = await evalJs(`(() => {
        const lh = document.querySelector('[data-tool="combine-left-col"] .combine-col-head');
        const rh = document.querySelector('[data-tool="combine-right-col"] .combine-col-head');
        const ls = document.querySelector('[data-tool="combine-left-scroll"]');
        return {
          leftH: lh ? lh.getBoundingClientRect().height : -1,
          rightH: rh ? rh.getBoundingClientRect().height : -1,
          scrollTopY: ls ? ls.getBoundingClientRect().top : -1,
        };
      })()`);
      assert(
        Math.abs(headAfterSel.leftH - headBeforeSel.leftH) <= 0.5 &&
        Math.abs(headAfterSel.leftH - headAfterSel.rightH) <= 0.5 &&
        Math.abs(headAfterSel.scrollTopY - headBeforeSel.scrollTopY) <= 0.5,
        `Suite 39 [${lang}]: Left header height shifted after clearing selection: before=${JSON.stringify(headBeforeSel)}, after=${JSON.stringify(headAfterSel)}`
      );
      assert(
        (await evalJs(`document.querySelectorAll('[data-tool="combine-out-card"]').length`)) === 7 &&
        !(await evalJs(`!!document.querySelector('[data-tool="combine-add-selected"]')`)),
        `Suite 39 [${lang}]: Shift-range add did not insert 3 pages or did not clear left selection`
      );

      // 8. Pointer drag alpha page 4 (idx 3) to right half of output card 0 -> inserts at index 1 (between card 0 and card 1)
      await evalJs(`(() => {
        const src = document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(docAId)} + '"][data-page-index="3"]');
        const dst0 = document.querySelectorAll('[data-tool="combine-out-card"]')[0];
        const sr = src.getBoundingClientRect();
        const dr = dst0.getBoundingClientRect();
        src.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, cancelable: true, button: 0, pointerId: 11, clientX: sr.left + sr.width / 2, clientY: sr.top + sr.height / 2 }));
        window.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, cancelable: true, pointerId: 11, clientX: sr.left + sr.width / 2 + 12, clientY: sr.top + sr.height / 2 }));
        window.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, cancelable: true, pointerId: 11, clientX: dr.left + dr.width * 0.78, clientY: dr.top + dr.height / 2 }));
      })()`);
      await sleep(70);
      const dragInsertCheck = await evalJs(`(() => {
        const dst0 = document.querySelectorAll('[data-tool="combine-out-card"]')[0];
        return {
          ghost: !!document.querySelector('[data-tool="org-drag-ghost"]'),
          dropAfter: !!dst0?.querySelector('.org-drop-line.after'),
        };
      })()`);
      assert(dragInsertCheck.ghost && dragInsertCheck.dropAfter, `Suite 39 [${lang}]: Left->right pointer drag preview failed: ${JSON.stringify(dragInsertCheck)}`);
      await evalJs(`window.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, cancelable: true, pointerId: 11 }))`);
      await sleep(80);
      const afterDropOrder = await evalJs(`Array.from(document.querySelectorAll('[data-tool="combine-out-card"]')).slice(0, 3).map(el => el.innerText.replace(/\\s+/g, ' ').trim())`);
      assert(
        afterDropOrder[0].includes('beta_doc.pdf') && afterDropOrder[0].includes('1') &&
        afterDropOrder[1].includes('alpha_doc.pdf') && afterDropOrder[1].includes('4') &&
        afterDropOrder[2].includes('beta_doc.pdf') && afterDropOrder[2].includes('3'),
        `Suite 39 [${lang}]: Drag-drop did not insert alpha p4 between beta p1 and beta p3: ${JSON.stringify(afterDropOrder)}`
      );

      // 9. Esc while dragging cancels drag WITHOUT closing modal or changing pages
      await evalJs(`(() => {
        const src = document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(docAId)} + '"][data-page-index="4"]');
        const dst0 = document.querySelectorAll('[data-tool="combine-out-card"]')[0];
        const sr = src.getBoundingClientRect();
        const dr = dst0.getBoundingClientRect();
        src.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, cancelable: true, button: 0, pointerId: 12, clientX: sr.left + sr.width / 2, clientY: sr.top + sr.height / 2 }));
        window.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, cancelable: true, pointerId: 12, clientX: dr.left + dr.width * 0.25, clientY: dr.top + dr.height / 2 }));
      })()`);
      await sleep(50);
      assert(await evalJs(`!!document.querySelector('[data-tool="org-drag-ghost"]')`), `Suite 39 [${lang}]: Drag ghost not visible before Esc`);
      await keyPress("Escape", "Escape");
      await sleep(80);
      assert(
        await evalJs(`!document.querySelector('[data-tool="org-drag-ghost"]') && !!document.querySelector('[data-tool="combine-modal"]') && document.querySelectorAll('[data-tool="combine-out-card"]').length === 8`),
        `Suite 39 [${lang}]: Esc during drag must abort drag and keep modal + 8 cards`
      );

      // 10. Right side: pointer drag reorder (card 0 after card 1), rotate right, delete card 1 via Delete key
      await evalJs(`(() => {
        const cards = document.querySelectorAll('[data-tool="combine-out-card"]');
        const r0 = cards[0].getBoundingClientRect();
        const r1 = cards[1].getBoundingClientRect();
        cards[0].dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, cancelable: true, button: 0, pointerId: 13, clientX: r0.left + r0.width / 2, clientY: r0.top + r0.height / 2 }));
        window.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, cancelable: true, pointerId: 13, clientX: r0.left + r0.width / 2 + 12, clientY: r0.top + r0.height / 2 }));
        window.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, cancelable: true, pointerId: 13, clientX: r1.left + r1.width * 0.8, clientY: r1.top + r1.height / 2 }));
        window.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, cancelable: true, pointerId: 13 }));
      })()`);
      await sleep(80);
      // Now card 0 is alpha p4, card 1 is beta p1. Select card 0 and rotate right (+90°).
      await evalJs(`document.querySelectorAll('[data-tool="combine-out-card"]')[0]?.click()`);
      await sleep(50);
      await evalJs(`document.querySelector('[data-tool="combine-rotate-right"]')?.click()`);
      await sleep(50);
      const rotBadge0 = await evalJs(`document.querySelectorAll('[data-tool="combine-out-card"]')[0]?.querySelector('[data-tool="org-rot-badge"]')?.textContent?.trim()`);
      assert(rotBadge0 === "90°", `Suite 39 [${lang}]: Expected 90° badge on card 0, got ${rotBadge0}`);
      // Select card 1 (beta p1) and press Delete -> 7 cards remain
      await evalJs(`document.querySelectorAll('[data-tool="combine-out-card"]')[1]?.click()`);
      await sleep(50);
      await keyPress("Delete", "Delete");
      await sleep(70);
      assert(
        (await evalJs(`document.querySelectorAll('[data-tool="combine-out-card"]').length`)) === 7,
        `Suite 39 [${lang}]: Delete key did not remove selected right card`
      );

      // 11. Drop another PDF while modal is open -> opens as tab, appears at bottom of left column expanded, picked pages kept
      await evalJs(`window.__E2E_EMIT__("tauri://drag-drop", { paths: ["C:\\\\Temp\\\\gamma_dropped.pdf"], position: { x: 400, y: 400 } })`);
      assert(
        await waitForCond(`document.querySelectorAll('[data-tool="combine-group"]').length === 3`, 2000, 30),
        `Suite 39 [${lang}]: Dropping PDF while modal open did not add 3rd group`
      );
      const dropGroupState = await evalJs(`(() => {
        const groups = Array.from(document.querySelectorAll('[data-tool="combine-group"]'));
        const last = groups[groups.length - 1];
        return {
          name: last?.querySelector('.combine-group-name')?.textContent?.trim() || '',
          expanded: last?.querySelector('[data-tool="combine-group-toggle"]')?.getAttribute('aria-expanded') === 'true',
          pickedCount: document.querySelectorAll('[data-tool="combine-out-card"]').length,
        };
      })()`);
      assert(
        dropGroupState.name === "gamma_dropped.pdf" && dropGroupState.expanded && dropGroupState.pickedCount === 7,
        `Suite 39 [${lang}]: Dropped PDF group state invalid: ${JSON.stringify(dropGroupState)}`
      );

      // 12. Error on create -> stays in modal, shows error, picked pages remain intact
      await evalJs(`window.__E2E_COMBINE_FAIL__ = "Disk read failure";`);
      await evalJs(`document.querySelector('[data-tool="combine-create"]')?.click()`);
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="combine-error"]')`, 1500, 25),
        `Suite 39 [${lang}]: Combine error banner did not appear`
      );
      const errCheck39 = await evalJs(`({
        err: document.querySelector('[data-tool="combine-error"]')?.textContent?.trim() || '',
        modalOpen: !!document.querySelector('[data-tool="combine-modal"]'),
        pickedCount: document.querySelectorAll('[data-tool="combine-out-card"]').length,
      })`);
      assert(
        errCheck39.modalOpen &&
        errCheck39.pickedCount === 7 &&
        errCheck39.err === (lang === "vi" ? "Không ghép được trang." : "Could not combine the pages."),
        `Suite 39 [${lang}]: Error handling mismatch: ${JSON.stringify(errCheck39)}`
      );

      // 13. Discard confirmation on close with >= 2 pages: Cancel -> Stay keeps modal open
      await evalJs(`document.querySelector('[data-tool="combine-cancel"]')?.click()`);
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="combine-discard-confirm"]')`, 1000, 25),
        `Suite 39 [${lang}]: Discard confirm dialog did not appear`
      );
      const discText39 = await evalJs(`document.querySelector('[data-tool="combine-discard-confirm"]')?.innerText || ''`);
      assert(
        discText39.includes(lang === "vi" ? "Bỏ các trang đã nhặt?" : "Discard the picked pages?"),
        `Suite 39 [${lang}]: Discard question mismatch: ${discText39}`
      );
      if (lang === "en") assert(!VI_RE_39.test(discText39), `Suite 39 [en]: VI leak in discard confirm: ${discText39}`);
      await evalJs(`document.querySelector('[data-tool="combine-discard-stay"]')?.click()`);
      assert(
        await waitForCond(`!document.querySelector('[data-tool="combine-discard-confirm"]') && !!document.querySelector('[data-tool="combine-modal"]')`, 1000, 25),
        `Suite 39 [${lang}]: Stay button did not keep Combine modal open`
      );

      // 14. Successful Create -> sends exact CombinePage[] list + localized filename to Rust, opens unsaved dirty tab at end, shows toast
      const createBtnText39 = await evalJs(`document.querySelector('[data-tool="combine-create"]')?.textContent?.trim() || ''`);
      assert(
        createBtnText39 === (lang === "vi" ? "Tạo thẻ mới 7 trang" : "Create 7-page tab"),
        `Suite 39 [${lang}]: Create button text mismatch: ${createBtnText39}`
      );
      await evalJs(`window.__E2E_CALLS__ = []`);
      await evalJs(`document.querySelector('[data-tool="combine-create"]')?.click()`);
      assert(
        await waitForCond(`!document.querySelector('[data-tool="combine-modal"]')`, 2000, 30),
        `Suite 39 [${lang}]: Successful create did not close modal`
      );
      const createRes39 = await evalJs(`(() => {
        const call = window.__E2E_CALLS__.find(c => c.cmd === 'combine_pages_to_doc');
        const tabs = Array.from(document.querySelectorAll('.doc-tab'));
        const lastTab = tabs[tabs.length - 1];
        return {
          args: call?.args || null,
          activeIsLast: lastTab?.classList.contains('active') || false,
          lastTabText: lastTab?.textContent?.trim() || '',
          toast: document.querySelector('.toast')?.textContent?.trim() || '',
        };
      })()`);
      const expPrefix = lang === "vi" ? "Ghép " : "Combined ";
      const expPages = [
        { doc_id: docAId, page_index: 3, rotate_delta: 1 },
        { doc_id: docBId, page_index: 2, rotate_delta: 0 },
        { doc_id: docBId, page_index: 4, rotate_delta: 0 },
        { doc_id: docBId, page_index: 0, rotate_delta: 0 },
        { doc_id: docAId, page_index: 0, rotate_delta: 0 },
        { doc_id: docAId, page_index: 1, rotate_delta: 0 },
        { doc_id: docAId, page_index: 2, rotate_delta: 0 },
      ];
      assert(
        createRes39.args &&
        JSON.stringify(createRes39.args.pages) === JSON.stringify(expPages) &&
        /^.+ \d{4}-\d{2}-\d{2}\.pdf$/.test(createRes39.args.fileName) &&
        createRes39.args.fileName.startsWith(expPrefix),
        `Suite 39 [${lang}]: combine_pages_to_doc payload mismatch: ${JSON.stringify(createRes39.args)}`
      );
      assert(
        createRes39.activeIsLast &&
        createRes39.lastTabText.includes("*") &&
        createRes39.toast === (lang === "vi" ? "Đã tạo thẻ mới có 7 trang." : "Created a new tab with 7 pages."),
        `Suite 39 [${lang}]: Created tab or toast mismatch: ${JSON.stringify(createRes39)}`
      );

      // 15. Discard confirm -> Discard actually closes modal cleanly; also verify password prompt stacking + password notice
      await evalJs(`document.querySelector('[data-ribbon-tab="document"]')?.click()`);
      await sleep(70);
      await evalJs(`document.querySelector('[data-tool="combine-pages"]')?.click()`);
      await waitForCond(`!!document.querySelector('[data-tool="combine-src-add"]')`, 1500, 25);
      // Drop password-protected PDF while Combine modal is open -> password dialog appears ON TOP, unlock -> group opens -> picking shows password notice
      await evalJs(`window.__E2E_EMIT__("tauri://drag-drop", { paths: ["C:\\\\Temp\\\\locked_contract.pdf"], position: { x: 400, y: 400 } })`);
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="password-prompt-backdrop"]')`, 1500, 25),
        `Suite 39 [${lang}]: Password prompt did not open on top of Combine modal`
      );
      const zCheck = await evalJs(`({
        pwZ: Number(getComputedStyle(document.querySelector('[data-tool="password-prompt-backdrop"]')).zIndex) || 0,
        combZ: Number(getComputedStyle(document.querySelector('[data-tool="combine-backdrop"]')).zIndex) || 0,
      })`);
      assert(zCheck.pwZ > zCheck.combZ, `Suite 39 [${lang}]: Password prompt must stack above Combine modal: ${JSON.stringify(zCheck)}`);
      await evalJs(`(() => {
        const inp = document.querySelector('[data-tool="password-prompt-backdrop"] input[type="password"]');
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
        setter.call(inp, 'secret123');
        inp.dispatchEvent(new Event('input', { bubbles: true }));
      })()`);
      await sleep(40);
      await evalJs(`document.querySelector('[data-tool="password-prompt-backdrop"] .primary-btn')?.click()`);
      assert(
        await waitForCond(`!document.querySelector('[data-tool="password-prompt-backdrop"]') && Array.from(document.querySelectorAll('.combine-group-name')).some(el => el.textContent.trim() === 'locked_contract.pdf')`, 2000, 30),
        `Suite 39 [${lang}]: Unlocked PDF did not appear in Combine modal`
      );
      await evalJs(`(() => {
        const groups = Array.from(document.querySelectorAll('[data-tool="combine-group"]'));
        const locked = groups.find(g => g.querySelector('.combine-group-name')?.textContent?.trim() === 'locked_contract.pdf');
        locked?.querySelectorAll('[data-tool="combine-src-add"]')[0]?.click();
        locked?.querySelectorAll('[data-tool="combine-src-add"]')[1]?.click();
      })()`);
      await sleep(70);
      const pwNotice = await evalJs(`document.querySelector('[data-tool="combine-password-notice"]')?.textContent?.trim() || ''`);
      const expPwNotice =
        lang === "vi"
          ? "Tệp mới dùng mật khẩu của “locked_contract.pdf”."
          : "The new file uses the password of “locked_contract.pdf”.";
      assert(pwNotice === expPwNotice, `Suite 39 [${lang}]: Password notice mismatch: ${pwNotice}`);
      await evalJs(`document.querySelector('[data-tool="combine-cancel"]')?.click()`);
      assert(
        await waitForCond(`!!document.querySelector('[data-tool="combine-discard-confirm"]')`, 1000, 25),
        `Suite 39 [${lang}]: Second discard confirm did not appear`
      );
      await evalJs(`document.querySelector('[data-tool="combine-discard-yes"]')?.click()`);
      assert(
        await waitForCond(`!document.querySelector('[data-tool="combine-modal"]')`, 1000, 25),
        `Suite 39 [${lang}]: Discard button did not close Combine modal`
      );
    }

    // 16. Shortcut isolation (no Ctrl+Z/Y/W/S/R/P/U/F11/Ctrl+A leaking to background doc),
    //     password prompt Escape exception, and auto-pruning when a source tab disappears
    await closeAllTabs39();
    await evalJs(`window.dispatchEvent(new CustomEvent('rustpdf:open-external-files', { detail: ['C:\\\\Temp\\\\alpha_doc.pdf', 'C:\\\\Temp\\\\beta_doc.pdf'] }))`);
    assert(
      await waitForCond(`document.querySelectorAll('.doc-tab').length === 2`, 2000, 30),
      "Suite 39 [fix2]: Expected 2 open PDF tabs"
    );
    const fix2Tabs = await evalJs(`Array.from(document.querySelectorAll('.doc-tab')).map(el => ({ id: el.dataset.docId, text: el.textContent.trim() }))`);
    const fix2AlphaId = fix2Tabs.find(x => x.text.includes('alpha_doc.pdf')).id;
    const fix2BetaId = fix2Tabs.find(x => x.text.includes('beta_doc.pdf')).id;

    // Make beta dirty/undoable so Ctrl+Z / Ctrl+Y would mutate it if leaked
    await evalJs(`document.querySelector('[data-ribbon-tab="page"]')?.click()`);
    await sleep(70);
    await evalJs(`document.querySelector('[data-ribbon-tab="document"]').click()`);
    await sleep(60);
    await evalJs(`document.querySelector('[data-tool="rotate-right"]')?.click()`);
    await sleep(100);
    await evalJs(`document.querySelector('[data-tool="combine-pages"]')?.click()`);
    assert(
      await waitForCond(`!!document.querySelector('[data-tool="combine-modal"]')`, 1500, 25),
      "Suite 39 [fix2]: Combine modal did not open"
    );

    // Install bubble spy + reset IPC log + snapshot rulers & tab count
    const beforeFix2 = await evalJs(`(() => {
      window.__E2E_CALLS__ = [];
      window.__COMBINE_LEAKED_KEYS__ = [];
      window.__COMBINE_KEY_SPY__ = (e) => {
        if (e.ctrlKey || e.metaKey || e.key === 'F11') {
          window.__COMBINE_LEAKED_KEYS__.push({ key: e.key, ctrl: e.ctrlKey, prevented: e.defaultPrevented });
        }
      };
      window.addEventListener('keydown', window.__COMBINE_KEY_SPY__);
      return {
        tabs: document.querySelectorAll('.doc-tab').length,
        rulers: !!document.querySelector('.ruler-top'),
      };
    })()`);

    for (const [k, c, m] of [
      ["z", "KeyZ", 2],
      ["y", "KeyY", 2],
      ["w", "KeyW", 2],
      ["s", "KeyS", 2],
      ["r", "KeyR", 2],
      ["p", "KeyP", 2],
      ["u", "KeyU", 2],
      ["F11", "F11", 0],
    ]) {
      await keyPress(k, c, m);
      await sleep(35);
    }
    // Also test Ctrl+A while Combine modal is open -> must NOT call get_page_text_map on PageCanvas
    await keyPress("a", "KeyA", 2);
    await sleep(60);

    const afterFix2 = await evalJs(`(() => {
      window.removeEventListener('keydown', window.__COMBINE_KEY_SPY__);
      const forbidden = ['undo', 'redo', 'close_doc', 'save_doc', 'plugin:window|set_fullscreen', 'get_page_text_map'];
      const leakedCalls = window.__E2E_CALLS__.filter(c => forbidden.includes(c.cmd)).map(c => c.cmd);
      return {
        leakedKeys: window.__COMBINE_LEAKED_KEYS__,
        leakedCalls,
        tabs: document.querySelectorAll('.doc-tab').length,
        rulers: !!document.querySelector('.ruler-top'),
        modalOpen: !!document.querySelector('[data-tool="combine-modal"]'),
        printOpen: !!document.querySelector('[data-tool="print-modal"], .print-modal-card'),
        closePromptOpen: !!document.querySelector('[data-tool="confirm-discard"]'),
      };
    })()`);
    assert(
      afterFix2.leakedKeys.length === 0 &&
      afterFix2.leakedCalls.length === 0 &&
      afterFix2.tabs === beforeFix2.tabs &&
      afterFix2.rulers === beforeFix2.rulers &&
      afterFix2.modalOpen &&
      !afterFix2.printOpen &&
      !afterFix2.closePromptOpen,
      `Suite 39 [fix2]: Shortcuts leaked behind Combine modal: ${JSON.stringify(afterFix2)}`
    );

    // Password prompt exception: Escape closes ONLY the password prompt, keeping Combine modal open
    await evalJs(`window.__E2E_EMIT__("tauri://drag-drop", { paths: ["C:\\\\Temp\\\\locked_esc_test.pdf"], position: { x: 400, y: 400 } })`);
    assert(
      await waitForCond(`!!document.querySelector('[data-tool="password-prompt-backdrop"]')`, 1500, 25),
      "Suite 39 [fix2]: Password prompt did not open for Escape test"
    );
    await keyPress("Escape", "Escape");
    assert(
      await waitForCond(`!document.querySelector('[data-tool="password-prompt-backdrop"]') && !!document.querySelector('[data-tool="combine-modal"]')`, 1000, 25),
      "Suite 39 [fix2]: Escape while password prompt open must close only password prompt"
    );

    // Source tab disappearing externally -> picked pages from that tab are auto-pruned so Create succeeds
    await evalJs(`document.querySelector('[data-tool="combine-group"][data-doc-id="' + ${JSON.stringify(fix2AlphaId)} + '"] [data-tool="combine-group-toggle"]')?.click()`);
    await waitForCond(`!!document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(fix2AlphaId)} + '"][data-page-index="1"]')`, 1000, 25);
    await evalJs(`(() => {
      document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(fix2AlphaId)} + '"][data-page-index="0"] [data-tool="combine-src-add"]')?.click();
      document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(fix2BetaId)} + '"][data-page-index="2"] [data-tool="combine-src-add"]')?.click();
      document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(fix2AlphaId)} + '"][data-page-index="1"] [data-tool="combine-src-add"]')?.click();
    })()`);
    await sleep(80);
    assert(
      (await evalJs(`document.querySelectorAll('[data-tool="combine-out-card"]').length`)) === 3,
      "Suite 39 [fix2]: Expected 3 picked cards before external source tab close"
    );
    // Simulate alpha_doc.pdf tab closing externally while Combine modal is open
    await evalJs(`document.querySelector('[data-tool="doc-tab"][data-doc-id="' + ${JSON.stringify(fix2AlphaId)} + '"] .doc-tab-close')?.click()`);
    assert(
      await waitForCond(`document.querySelectorAll('.doc-tab').length === 1 && document.querySelectorAll('[data-tool="combine-out-card"]').length === 1`, 1500, 25),
      `Suite 39 [fix2]: Closing alpha source tab must prune its picked pages from right column (remaining cards: ${await evalJs(`document.querySelectorAll('[data-tool="combine-out-card"]').length`)})`
    );
    await evalJs(`window.__E2E_CALLS__ = []`);
    await evalJs(`document.querySelector('[data-tool="combine-create"]')?.click()`);
    assert(
      await waitForCond(`!document.querySelector('[data-tool="combine-modal"]')`, 1500, 25),
      "Suite 39 [fix2]: Create after pruning closed source tab did not succeed"
    );
    const prunedPayload = await evalJs(`window.__E2E_CALLS__.find(c => c.cmd === 'combine_pages_to_doc')?.args?.pages || null`);
    assert(
      JSON.stringify(prunedPayload) === JSON.stringify([{ doc_id: fix2BetaId, page_index: 2, rotate_delta: 0 }]),
      `Suite 39 [fix2]: Expected only beta page 2 after pruning alpha, got ${JSON.stringify(prunedPayload)}`
    );

    // 17. Repeated page right-column thumbnail visibility survives LRU eviction when copy 1 scrolls out while copy 2 stays visible
    await closeAllTabs39();
    await evalJs(`window.dispatchEvent(new CustomEvent('rustpdf:open-external-files', { detail: ['C:\\\\Temp\\\\alpha_doc.pdf', 'C:\\\\Temp\\\\big200_doc.pdf'] }))`);
    assert(
      await waitForCond(`document.querySelectorAll('.doc-tab').length === 2`, 2000, 30),
      "Suite 39 [fix3]: Expected alpha_doc.pdf and big200_doc.pdf open"
    );
    const fix3Tabs = await evalJs(`Array.from(document.querySelectorAll('.doc-tab')).map(el => ({ id: el.dataset.docId, text: el.textContent.trim() }))`);
    const fix3AlphaId = fix3Tabs.find(x => x.text.includes('alpha_doc.pdf')).id;
    const fix3BigId = fix3Tabs.find(x => x.text.includes('big200_doc.pdf')).id;

    await evalJs(`document.querySelector('[data-ribbon-tab="document"]')?.click()`);
    await sleep(70);
    await evalJs(`document.querySelector('[data-tool="combine-pages"]')?.click()`);
    assert(
      await waitForCond(`!!document.querySelector('[data-tool="combine-modal"]')`, 1500, 25),
      "Suite 39 [fix3]: Combine modal did not open"
    );
    // Expand alpha_doc.pdf too (big200_doc.pdf is already expanded as active tab)
    await evalJs(`document.querySelector('[data-tool="combine-group"][data-doc-id="' + ${JSON.stringify(fix3AlphaId)} + '"] [data-tool="combine-group-toggle"]')?.click()`);
    await waitForCond(`!!document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(fix3AlphaId)} + '"][data-page-index="0"]')`, 1500, 25);

    // Pick alpha p1 (card 0), then add 9 filler pages (alpha pages 2..10), then pick alpha p1 AGAIN at card 10
    // so BOTH card 0 and card 10 are within rightScrollRef's IO rootMargin at scrollTop = 0,
    // and when scrolling just past card 0 + 260px rootMargin, card 0 exits IO while card 10 stays intersecting!
    await evalJs(`document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(fix3AlphaId)} + '"][data-page-index="0"] [data-tool="combine-src-add"]')?.click()`);
    await sleep(60);
    await evalJs(`(() => {
      const c1 = document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(fix3AlphaId)} + '"][data-page-index="1"]');
      const c9 = document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(fix3AlphaId)} + '"][data-page-index="9"]');
      c1.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
      c9.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, shiftKey: true }));
    })()`);
    await sleep(40);
    await evalJs(`document.querySelector('[data-tool="combine-add-selected"]')?.click()`);
    await sleep(60);
    // Pick alpha p1 a SECOND time -> card index 10 (same thumbKey as card 0!)
    await evalJs(`document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(fix3AlphaId)} + '"][data-page-index="0"] [data-tool="combine-src-add"]')?.click()`);
    await sleep(60);
    // Add 27 more filler pages (alpha pages 2..10 x3) so right column has plenty of scroll height below card 10
    for (let rep = 0; rep < 3; rep++) {
      await evalJs(`(() => {
        const c1 = document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(fix3AlphaId)} + '"][data-page-index="1"]');
        const c9 = document.querySelector('[data-tool="combine-src-card"][data-doc-id="' + ${JSON.stringify(fix3AlphaId)} + '"][data-page-index="9"]');
        c1.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
        c9.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, shiftKey: true }));
      })()`);
      await sleep(40);
      await evalJs(`document.querySelector('[data-tool="combine-add-selected"]')?.click()`);
      await sleep(60);
    }

    // Collapse alpha_doc.pdf on the left so ONLY the right column references alpha p1's thumbKey
    await evalJs(`document.querySelector('[data-tool="combine-group"][data-doc-id="' + ${JSON.stringify(fix3AlphaId)} + '"] [data-tool="combine-group-toggle"]')?.click()`);
    await sleep(80);

    // Step A: Scroll right column to top and wait for IO to mark BOTH card 0 and card 10 intersecting!
    const fix3Geom = await evalJs(`(() => {
      const scroller = document.querySelector('[data-tool="combine-right-zone"]');
      scroller.scrollTop = 0;
      const sr = scroller.getBoundingClientRect();
      const cards = document.querySelectorAll('[data-tool="combine-out-card"]');
      const c0 = cards[0];
      const c10 = cards[10];
      const r0 = c0.getBoundingClientRect();
      const r10 = c10.getBoundingClientRect();
      return {
        totalCards: cards.length,
        clientH: scroller.clientHeight,
        scrollH: scroller.scrollHeight,
        c0Bottom: r0.bottom - sr.top,
        c10Top: r10.top - sr.top,
        c10Bottom: r10.bottom - sr.top,
        c0Key: c0.dataset.thumbKey,
        c10Key: c10.dataset.thumbKey,
      };
    })()`);
    assert(
      fix3Geom.totalCards === 38 &&
      fix3Geom.c0Key &&
      fix3Geom.c0Key === fix3Geom.c10Key &&
      fix3Geom.c10Top < fix3Geom.clientH + 220,
      `Suite 39 [fix3]: Expected 38 cards with card 10 intersecting at scrollTop=0: ${JSON.stringify(fix3Geom)}`
    );
    await sleep(220);
    await waitForCond(
      `(() => {
        const cards = document.querySelectorAll('[data-tool="combine-out-card"]');
        const img0 = cards[0]?.querySelector('img');
        const img10 = cards[10]?.querySelector('img');
        return !!(img0 && img0.naturalWidth > 0 && img10 && img10.naturalWidth > 0);
      })()`,
      2500,
      30
    );

    // Step B: Scroll right column just far enough that ONLY card 0 exits IO (> 260px above top) while card 10 stays intersecting & visible!
    const targetRightScroll = fix3Geom.c0Bottom + 290;
    await evalJs(`document.querySelector('[data-tool="combine-right-zone"]').scrollTop = ${Math.round(targetRightScroll)}`);
    await sleep(220);

    // Verify card 10 is visibly inside the right viewport while card 0 is > 270px above it
    const visGeom = await evalJs(`(() => {
      const sc = document.querySelector('[data-tool="combine-right-zone"]');
      const sr = sc.getBoundingClientRect();
      const cards = document.querySelectorAll('[data-tool="combine-out-card"]');
      const r0 = cards[0].getBoundingClientRect();
      const r10 = cards[10].getBoundingClientRect();
      return {
        c0AboveBy: sr.top - r0.bottom,
        c10Visible: r10.bottom > sr.top && r10.top < sr.bottom,
      };
    })()`);
    assert(
      visGeom.c0AboveBy > 270 && visGeom.c10Visible,
      `Suite 39 [fix3]: Geometry setup mismatch: ${JSON.stringify(visGeom)} (geom=${JSON.stringify(fix3Geom)})`
    );

    // Step C: Scroll big200_doc.pdf on the left through all 200 pages so > 160 unique thumbs evict alpha p1 from LRU cache
    await evalJs(`window.__E2E_CALLS__ = []`);
    for (let step = 0; step <= 26; step++) {
      await evalJs(`(() => {
        const ls = document.querySelector('[data-tool="combine-left-scroll"]');
        const maxTop = Math.max(0, ls.scrollHeight - ls.clientHeight);
        ls.scrollTop = Math.round((maxTop * ${step}) / 26);
      })()`);
      await sleep(55);
    }
    await sleep(300);

    const fix3Res = await evalJs(`(() => {
      const fetchedBigPages = new Set(
        window.__E2E_CALLS__
          .filter(c => c.cmd === 'render_thumbnail' && c.args.docId === ${JSON.stringify(fix3BigId)})
          .map(c => c.args.pageIndex)
      ).size;
      const c10 = document.querySelectorAll('[data-tool="combine-out-card"]')[10];
      const img10 = c10?.querySelector('img');
      return {
        fetchedBigPages,
        hasImg: !!img10,
        src: img10?.getAttribute('src') || '',
        naturalWidth: img10?.naturalWidth || 0,
        hasPlaceholder: !!c10?.querySelector('.org-card-placeholder'),
      };
    })()`);
    assert(
      fix3Res.fetchedBigPages >= 165,
      `Suite 39 [fix3]: Expected >= 165 big200 thumbnails rendered to trigger 160-entry LRU eviction, got ${fix3Res.fetchedBigPages}`
    );
    assert(
      fix3Res.hasImg && fix3Res.src.startsWith("blob:") && fix3Res.naturalWidth > 0 && !fix3Res.hasPlaceholder,
      `Suite 39 [fix3]: Visible duplicate card 10 turned blank after LRU eviction: ${JSON.stringify(fix3Res)}`
    );

    await evalJs(`document.querySelector('[data-tool="combine-cancel"]')?.click()`);
    await waitForCond(`!!document.querySelector('[data-tool="combine-discard-confirm"]')`, 1000, 25);
    await evalJs(`document.querySelector('[data-tool="combine-discard-yes"]')?.click()`);
    await waitForCond(`!document.querySelector('[data-tool="combine-modal"]')`, 1000, 25);

    await closeAllTabs39();
    await send("Emulation.setDeviceMetricsOverride", { width: 1360, height: 860, deviceScaleFactor: 1, mobile: false });
    assert(exceptions.length === 0, `Suite 39: Uncaught JS exceptions: ${JSON.stringify(exceptions)}`);
    console.log("SUITE 39 PASS: Combine Pages Studio (VI & EN at 1366x768, 3 Entry Points, Picking, Pointer Drag & Esc, Reorder/Rotate/Delete, Drop File, Create, Error, Discard, Shortcut Isolation, Prune Closed Source, Repeated Thumb Visibility)");
    }
    if (await startPart("40-40")) {
    // =========================================================================
    // SUITE 40: Merge Files (order of picked and dropped files, reordering, passwords, payload) and
    // the ribbon keeping every tool in view
    // =========================================================================
    await evalJs(`window.__E2E_CALLS__ = []`);
    for (const lang of ["vi", "en"]) {
      await closeAllTabs39();
      if ((await evalJs(`document.documentElement.lang`)) !== lang) {
        await evalJs(`document.querySelector('[data-tool="toggle-lang"]').click()`);
        await sleep(100);
      }
      for (const width of [1366, 960]) {
        await send("Emulation.setDeviceMetricsOverride", { width, height: 768, deviceScaleFactor: 1, mobile: false });
        for (const tab of ["home", "edit", "review", "page", "document", "protect"]) {
          await evalJs(`document.querySelector('[data-ribbon-tab="${tab}"]').click()`);
          await sleep(60);
          const bar = await evalJs(`(() => {
            const bar = document.querySelector('.ribbon-bar');
            const right = bar.getBoundingClientRect().right;
            const tools = Array.from(bar.querySelectorAll('.tool-btn'));
            const names = tools.map(b => b.dataset.tool);
            return {
              hidden: tools.filter(b => b.getBoundingClientRect().right > right + 1).map(b => b.dataset.tool),
              repeated: names.filter((n, i) => names.indexOf(n) !== i),
              nameless: tools.filter(b => !(b.querySelector('span')?.offsetWidth > 1) && !b.title).map(b => b.dataset.tool),
              groups: Array.from(bar.querySelectorAll('.ribbon-group')).filter(g => !g.getAttribute('aria-label')).length,
            };
          })()`);
          assert(
            bar.hidden.length === 0 && bar.repeated.length === 0 && bar.nameless.length === 0 && bar.groups === 0,
            `Suite 40 [${lang} ${width}]: ribbon tab ${tab}: ${JSON.stringify(bar)}`
          );
        }
      }
      await send("Emulation.setDeviceMetricsOverride", { width: 1366, height: 768, deviceScaleFactor: 1, mobile: false });

      // Files dropped together open as tabs in name order, whichever loads first
      await evalJs(`window.__E2E_EMIT__("tauri://drag-drop", { paths: ["C:\\\\Temp\\\\part10.pdf", "C:\\\\Temp\\\\part2.pdf", "C:\\\\Temp\\\\part1.pdf"], position: { x: 400, y: 400 } })`);
      assert(await waitForCond(`document.querySelectorAll('.doc-tab').length === 3`, 3000, 25), `Suite 40 [${lang}]: 3 dropped files did not open`);
      const tabNames = await evalJs(`Array.from(document.querySelectorAll('.doc-tab')).map(e => e.textContent.match(/part\\d+/)[0]).join()`);
      assert(tabNames === "part1,part2,part10", `Suite 40 [${lang}]: tabs open in the wrong order: ${tabNames}`);

      const names40 = () => evalJs(`Array.from(document.querySelectorAll('.merge-name')).map(e => e.textContent).join()`);
      const settled40 = () => waitForCond(`!!document.querySelector('[data-tool="merge-row"]') && !Array.from(document.querySelectorAll('[data-tool="merge-pages"]')).some(e => e.textContent === '…')`, 2500, 25);
      const rowPt = (i, frac = 0.5) => evalJs(`(() => { const r = document.querySelectorAll('[data-tool="merge-row"]')[${i}].getBoundingClientRect(); return { x: r.left + 200, y: r.top + r.height * ${frac} }; })()`);
      const createDisabled = () => evalJs(`document.querySelector('[data-tool="merge-create"]').disabled`);

      await evalJs(`document.querySelector('[data-ribbon-tab="document"]').click()`);
      await sleep(60);
      await evalJs(`document.querySelector('[data-tool="merge"]').click()`);
      assert(await waitForCond(`!!document.querySelector('[data-tool="merge-empty"]')`, 1500, 25), `Suite 40 [${lang}]: Merge Files did not open`);
      assert(await createDisabled(), `Suite 40 [${lang}]: an empty list must not merge`);

      // Windows returns a multi-file pick starting from the file clicked last
      await evalJs(`window.__NEXT_PICK_PDF__ = ["C:\\\\Temp\\\\c10.pdf", "C:\\\\Temp\\\\c1.pdf", "C:\\\\Temp\\\\c2.pdf"]`);
      await evalJs(`document.querySelector('[data-tool="merge-add-files"]').click()`);
      await settled40();
      assert((await names40()) === "c1.pdf,c2.pdf,c10.pdf", `Suite 40 [${lang}]: picked files not in name order: ${await names40()}`);
      // Later files go to the end and leave the list alone
      await evalJs(`window.__E2E_EMIT__("tauri://drag-drop", { paths: ["C:\\\\Temp\\\\b.jpg", "C:\\\\Temp\\\\a.pdf"], position: { x: 400, y: 400 } })`);
      assert(await waitForCond(`document.querySelectorAll('[data-tool="merge-row"]').length === 5`, 1500, 25), `Suite 40 [${lang}]: dropped files did not join the list`);
      await settled40();
      assert((await names40()) === "c1.pdf,c2.pdf,c10.pdf,a.pdf,b.jpg", `Suite 40 [${lang}]: ${await names40()}`);
      assert(await evalJs(`document.querySelectorAll('.doc-tab').length === 3`), `Suite 40 [${lang}]: a drop on the list must not open tabs`);

      await evalJs(`document.querySelectorAll('[data-tool="merge-up"]')[4].click()`);
      await evalJs(`document.querySelectorAll('[data-tool="merge-down"]')[0].click()`);
      await sleep(50);
      assert((await names40()) === "c2.pdf,c1.pdf,c10.pdf,b.jpg,a.pdf", `Suite 40 [${lang}]: arrows: ${await names40()}`);

      // Drag the last row above the first, then try again and press Escape
      for (const commit of [true, false]) {
        const from = await rowPt(4);
        const to = await rowPt(0, 0.1);
        await mouseMove(from.x, from.y);
        await mouseDown(from.x, from.y);
        for (let s = 1; s <= 6; s++) await mouseMove(from.x, from.y + ((to.y - from.y) * s) / 6, 1);
        assert(await evalJs(`!!document.querySelector('.merge-row.drop-before')`), `Suite 40 [${lang}]: no drop marker while dragging`);
        if (!commit) await keyPress("Escape", "Escape");
        await mouseUp(to.x, to.y);
        await sleep(60);
        assert((await names40()) === "a.pdf,c2.pdf,c1.pdf,c10.pdf,b.jpg", `Suite 40 [${lang}]: drag commit=${commit}: ${await names40()}`);
      }
      assert(await evalJs(`!!document.querySelector('[data-tool="merge-modal"]')`), `Suite 40 [${lang}]: Escape during a drag closed the dialog`);

      // Two chosen rows move together from the keyboard
      const r3 = await rowPt(3);
      const r4 = await rowPt(4);
      await mouseDown(r3.x, r3.y); await mouseUp(r3.x, r3.y);
      await mouseDown(r4.x, r4.y, "left", 1, 1, 2); await mouseUp(r4.x, r4.y, "left", 0, 1, 2);
      await keyPress("ArrowUp", "ArrowUp", 1);
      await sleep(50);
      assert((await names40()) === "a.pdf,c2.pdf,c10.pdf,b.jpg,c1.pdf", `Suite 40 [${lang}]: Alt+Up on two rows: ${await names40()}`);

      await evalJs(`document.querySelector('[data-tool="merge-add-tabs"]').click()`);
      await settled40();
      assert(await evalJs(`document.querySelectorAll('[data-tool="merge-row"]').length === 8 && !document.querySelector('[data-tool="merge-add-tabs"]')`), `Suite 40 [${lang}]: open tabs were not added`);

      // A protected and a broken file hold the merge back until they are dealt with
      await evalJs(`window.__E2E_EMIT__("tauri://drag-drop", { paths: ["C:\\\\Temp\\\\locked_m.pdf", "C:\\\\Temp\\\\broken_m.pdf", "C:\\\\Temp\\\\notes.txt"], position: { x: 400, y: 400 } })`);
      assert(await waitForCond(`document.querySelectorAll('[data-tool="merge-row"]').length === 10`, 1500, 25), `Suite 40 [${lang}]: expected 10 rows`);
      assert(await waitForCond(`!!document.querySelector('[data-tool="merge-password"]') && !!document.querySelector('.merge-detail.error')`, 1500, 25), `Suite 40 [${lang}]: password or error row missing`);
      assert(await createDisabled(), `Suite 40 [${lang}]: must not merge with a broken file listed`);
      const wideLeak = lang === "en" && (await evalJs(`new RegExp("${viRe}").test(document.querySelector('[data-tool="merge-modal"]').innerText)`));
      assert(!wideLeak, `Suite 40: Vietnamese text in the English dialog`);
      await evalJs(`document.querySelector('.merge-detail.error').closest('.merge-row').querySelector('[data-tool="merge-remove"]').click()`);
      for (const pw of ["wrong", "secret"]) {
        await evalJs(`document.querySelector('[data-tool="merge-password"]').focus()`);
        await send("Input.insertText", { text: pw });
        await evalJs(`document.querySelector('[data-tool="merge-unlock"]').click()`);
        await sleep(120);
        assert((await evalJs(`!!document.querySelector('[data-tool="merge-password"]')`)) === (pw === "wrong"), `Suite 40 [${lang}]: password "${pw}" handled wrongly`);
      }
      assert(await evalJs(`!!document.querySelector('[data-tool="merge-password-notice"]')`), `Suite 40 [${lang}]: no notice that the result is protected`);

      // The merge gets exactly the list on screen, and the result opens in a new tab
      const shown = (await names40()).split(",");
      await evalJs(`window.__E2E_CALLS__ = []`);
      await evalJs(`window.__E2E_FAIL_ONCE__ = { cmd: 'merge_files_to_doc', error: 'Sim' }`);
      await evalJs(`document.querySelector('[data-tool="merge-create"]').click()`);
      assert(await waitForCond(`!!document.querySelector('[data-tool="merge-error"]')`, 1500, 25), `Suite 40 [${lang}]: a failed merge must say so and keep the list`);
      await evalJs(`window.__E2E_CALLS__ = []`);
      await evalJs(`document.querySelector('[data-tool="merge-create"]').click()`);
      assert(await waitForCond(`!document.querySelector('[data-tool="merge-modal"]') && document.querySelectorAll('.doc-tab').length === 4`, 2500, 25), `Suite 40 [${lang}]: merged tab did not open`);
      const sent = await evalJs(`window.__E2E_CALLS__.find(c => c.cmd === 'merge_files_to_doc').args`);
      const sentNames = sent.inputs.map((i) => (i.kind === "doc" ? "tab" : i.path.split("\\").pop()));
      assert(
        sentNames.join() === shown.map((n) => (/^part\d+\.pdf$/.test(n) ? "tab" : n)).join() &&
          sentNames.length === 9 &&
          sent.inputs.find((i) => i.path?.includes("locked_m")).password === "secret" &&
          sent.fileName.startsWith(lang === "vi" ? "Gộp " : "Merged "),
        `Suite 40 [${lang}]: merge payload differs from the list: ${JSON.stringify(sent)} vs ${shown}`
      );

      // "Apply to all pages" ticked in one window must not reach the next one
      await evalJs(`document.querySelector('[data-ribbon-tab="page"]').click()`);
      await sleep(60);
      await evalJs(`document.querySelector('[data-tool="resize-page"]').click()`);
      await sleep(80);
      await evalJs(`document.querySelector('.modal-body input[type="checkbox"]').click()`);
      assert(await evalJs(`document.querySelector('.modal-body input[type="checkbox"]').checked`), `Suite 40 [${lang}]: could not tick all pages`);
      await keyPress("Escape", "Escape");
      await sleep(80);
      await evalJs(`document.querySelector('[data-tool="split-page"]').click()`);
      await sleep(80);
      assert(!(await evalJs(`document.querySelector('.modal-body input[type="checkbox"]').checked`)), `Suite 40 [${lang}]: Split Page opened with all pages ticked`);
      await keyPress("Escape", "Escape");
      await sleep(80);
      await evalJs(`document.querySelector('[data-tool="insert-image"], [data-ribbon-tab="edit"]').click()`);
      await sleep(60);
      await evalJs(`document.querySelector('[data-tool="insert-image"]').click()`);
      assert(await waitForCond(`!!document.querySelector('.obj-box.type-image.selected') && !document.querySelector('[data-tool="delete-obj"]').disabled`, 2000, 25), `Suite 40 [${lang}]: an inserted image must come selected`);
      await evalJs(`document.querySelector('[data-ribbon-tab="document"]').click()`);
      await sleep(60);

      // Leaving with a list asks first
      await evalJs(`document.querySelector('[data-tool="merge"]').click()`);
      await sleep(80);
      await evalJs(`document.querySelector('[data-tool="merge-add-tabs"]').click()`);
      await settled40();
      await keyPress("Escape", "Escape");
      assert(await waitForCond(`!!document.querySelector('[data-tool="merge-discard-confirm"]')`, 1000, 25), `Suite 40 [${lang}]: Escape must ask before dropping the list`);
      await evalJs(`document.querySelector('[data-tool="merge-discard-yes"]').click()`);
      assert(await waitForCond(`!document.querySelector('[data-tool="merge-modal"]')`, 1000, 25), `Suite 40 [${lang}]: dialog did not close`);
    }
    await closeAllTabs39();
    await send("Emulation.setDeviceMetricsOverride", { width: 1360, height: 860, deviceScaleFactor: 1, mobile: false });
    assert(exceptions.length === 0, `Suite 40: Uncaught JS exceptions: ${JSON.stringify(exceptions)}`);
    console.log("SUITE 40 PASS: Merge Files order, reordering, passwords & payload; ribbon tools always in view (VI/EN, 1366 & 960)");
    }
    console.log(process.env.E2E_PART ? `PART ${process.env.E2E_PART} PASSED` : "\nALL 40 E2E SUITES PASSED!");
    ws.close();
  } finally {
    await cleanUp();
  }
}

main()
  .then(() => process.exit(0))
  .catch((err) => {
    console.error("E2E FULL FAILED:", err);
    process.exit(1);
  });
