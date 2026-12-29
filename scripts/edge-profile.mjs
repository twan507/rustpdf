// The throwaway Edge profile of an E2E run: making it, closing the Edge that uses it, deleting it.
import { execFile, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const PREFIX = "rustpdf-e2e-profile-";
// Names the Rust tests give their files. The app's own (rustpdf-windows, -detach-, -transfer-, -md-export-) differ.
const TEST_FILES = /^rustpdf(_|-(upd|svc|handoff|imgtxt|photoscan|block|ocr-search|tess-test)-)/;
const DAY_MS = 24 * 60 * 60 * 1000;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** Keeps Edge from downloading extensions, models and components into every new profile. */
export const QUIET_EDGE_FLAGS = [
  "--disable-extensions",
  "--disable-component-update",
  "--disable-background-networking",
];

export function createProfile() {
  return fs.mkdtempSync(path.join(os.tmpdir(), PREFIX));
}

/**
 * Ids of every Edge process started on `profile`. Its helpers carry the profile path too, and Edge can hand
 * over to another process at startup, so the id of the spawned process is not enough.
 */
function edgeProcesses(profile) {
  const name = path.basename(profile);
  const query =
    `Get-CimInstance Win32_Process -Filter "Name='msedge.exe'" -ErrorAction Stop | ` +
    `Where-Object { $_.CommandLine -and $_.CommandLine.Contains('${name}') } | ForEach-Object { $_.ProcessId }`;
  return new Promise((resolve, reject) => {
    execFile("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", query], (err, stdout) =>
      err ? reject(err) : resolve(stdout.split(/\s+/).filter(Boolean).map(Number))
    );
  });
}

/** Waits until no Edge process uses `profile`, ending those that are still there after `graceMs`. */
async function endEdge(profile, graceMs) {
  const start = Date.now();
  while (Date.now() - start < graceMs + 15000) {
    const ids = await edgeProcesses(profile);
    if (!ids.length) return;
    if (Date.now() - start >= graceMs) {
      for (const id of ids) {
        try { process.kill(id, "SIGKILL"); } catch {}
      }
    }
    await sleep(200);
  }
}

/** Tries for 5 s. The `maxRetries` of `rm` start over in every folder, which adds up to a minute. */
async function deleteFolder(folder) {
  const start = Date.now();
  for (;;) {
    try {
      return await fs.promises.rm(folder, { recursive: true, force: true });
    } catch (err) {
      if (Date.now() - start > 5000) throw err;
      await sleep(200);
    }
  }
}

/**
 * Deletes `profile` once its Edge is gone. Edge's helpers outlive the browser for up to a second and keep
 * files locked, so deleting right after closing it fails with EPERM.
 */
export async function removeProfile(profile, graceMs = 5000) {
  try {
    await endEdge(profile, graceMs);
  } catch (err) {
    console.warn(`WARNING: could not look for Edge processes: ${err.message}`);
  }
  try {
    await deleteFolder(profile);
  } catch (err) {
    console.warn(`WARNING: could not delete the Edge profile ${profile}: ${err.message}`);
  }
}

/** Frees what earlier work left on disk: files of interrupted runs and stale Cargo output. */
export async function cleanUpOldRuns() {
  await removeOldTestFiles();
  spawnSync(process.execPath, ["scripts/target-sweep.cjs"], { stdio: "inherit" });
}

/** Deletes what interrupted tests left in %TEMP%. Younger files may belong to a run in progress. */
async function removeOldTestFiles() {
  for (const name of fs.readdirSync(os.tmpdir())) {
    const isProfile = name.startsWith(PREFIX);
    if (!isProfile && !TEST_FILES.test(name)) continue;
    const file = path.join(os.tmpdir(), name);
    const stat = fs.lstatSync(file, { throwIfNoEntry: false });
    // Disk cleaners that empty a profile renew its modification time, so the creation time counts as well
    if (!stat || Date.now() - Math.min(stat.birthtimeMs, stat.mtimeMs) < DAY_MS) continue;
    try {
      await fs.promises.rm(file, { recursive: true, force: true });
    } catch (err) {
      // The interrupted run left its Edge open as well
      if (isProfile) await removeProfile(file, 0);
      else console.warn(`WARNING: could not delete ${file}: ${err.message}`);
    }
  }
}
