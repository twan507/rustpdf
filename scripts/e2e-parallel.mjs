// Runs the parts of e2e-full.mjs side by side, each in its own browser, against one dev server.
// Usage: node scripts/e2e-parallel.mjs [part ...]   e.g. node scripts/e2e-parallel.mjs 40-40
import { spawn } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import { removeOldProfiles } from "./edge-profile.mjs";

const source = fs.readFileSync("scripts/e2e-full.mjs", "utf8");
const parts = [...source.matchAll(/startPart\("([\d-]+)"\)/g)].map((m) => m[1]);
const chosen = process.argv.slice(2);
const unknown = chosen.filter((p) => !parts.includes(p));
if (unknown.length) {
  console.error(`Unknown part: ${unknown.join(", ")}. Parts: ${parts.join(", ")}`);
  process.exit(2);
}

await removeOldProfiles();

const port = await new Promise((resolve, reject) => {
  const srv = net.createServer();
  srv.on("error", reject);
  srv.listen(0, "127.0.0.1", () => {
    const { port } = srv.address();
    srv.close(() => resolve(port));
  });
});
const url = `http://127.0.0.1:${port}/`;
const vite = spawn(
  process.execPath,
  ["node_modules/vite/bin/vite.js", "--port", String(port), "--strictPort", "--host", "127.0.0.1"],
  { stdio: "ignore" }
);
let failed = 0;
try {
  let ready = false;
  for (let i = 0; i < 120 && !ready; i++) {
    ready = await fetch(url).then((r) => r.ok, () => false);
    if (!ready) await new Promise((r) => setTimeout(r, 250));
  }
  if (!ready) throw new Error("dev server did not start");
  const start = Date.now();
  await Promise.all(
    (chosen.length ? chosen : parts).map(
      (part) =>
        new Promise((resolve) => {
          const child = spawn(process.execPath, ["scripts/e2e-full.mjs"], {
            env: { ...process.env, E2E_PART: part, E2E_URL: url },
          });
          let out = "";
          child.stdout.on("data", (d) => (out += d));
          child.stderr.on("data", (d) => (out += d));
          child.on("close", (code) => {
            if (code !== 0) failed += 1;
            const secs = Math.round((Date.now() - start) / 1000);
            console.log(`--- part ${part}: ${code === 0 ? "PASS" : "FAIL"} after ${secs}s\n${out.trim()}`);
            resolve();
          });
        })
    )
  );
} finally {
  vite.kill();
}
console.log(failed ? `${failed} part(s) failed` : "ALL PARTS PASSED");
process.exit(failed ? 1 : 0);
