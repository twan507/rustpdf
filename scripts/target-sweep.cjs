#!/usr/bin/env node
// Xóa bản dựng Cargo không được đọc quá N ngày (mặc định 3), giữ bản đang dùng.
// Dùng: node scripts/target-sweep.cjs [thư mục target] [--days N] [--dry-run]
'use strict';

const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');

const args = process.argv.slice(2);
const dryRun = args.includes('--dry-run');
const di = args.indexOf('--days');
const days = di >= 0 ? Number(args[di + 1]) : 3;
const targetArg = args.find((a, i) => !a.startsWith('--') && args[i - 1] !== '--days');
const targetDir = path.resolve(targetArg || 'target');
const maxIdle = (Number.isFinite(days) && days > 0 ? days : 3) * 864e5;

function atimeOn() {
  if (process.platform !== 'win32') return true;
  try {
    const out = execFileSync('fsutil', ['behavior', 'query', 'disablelastaccess'], {
      encoding: 'utf8',
    });
    const m = out.match(/=\s*(\d+)/);
    return m ? Number(m[1]) % 2 === 0 : false;
  } catch {
    return false;
  }
}

function walk(p, f) {
  // Chỉ stat, không đọc tệp: không làm đổi giờ đọc (atime)
  let es;
  try {
    es = fs.readdirSync(p, { withFileTypes: true });
  } catch {
    return;
  }
  for (const e of es) {
    const q = path.join(p, e.name);
    if (e.isDirectory()) {
      walk(q, f);
    } else {
      try {
        f(q, fs.statSync(q));
      } catch {}
    }
  }
}

function size(p) {
  let t = 0;
  walk(p, (_q, s) => {
    t += s.size;
  });
  return t;
}

function lastUse(dir, skipJson) {
  let t = 0;
  walk(dir, (q, s) => {
    if (!(skipJson && q.endsWith('.json'))) {
      t = Math.max(t, s.atimeMs, s.mtimeMs);
    }
  });
  return (
    t ||
    (() => {
      try {
        return fs.statSync(dir).mtimeMs;
      } catch {
        return 0;
      }
    })()
  );
}

function rm(p, st) {
  const b = size(p);
  if (!dryRun) {
    try {
      fs.rmSync(p, { recursive: true, force: true, maxRetries: 2 });
    } catch {
      st.failed++;
      return;
    }
  }
  st.removed++;
  st.bytes += b;
}

function sweepProfile(dir, now, st) {
  const build = path.join(dir, 'build');
  if (fs.existsSync(build)) {
    for (const pkg of fs.readdirSync(build, { withFileTypes: true })) {
      if (!pkg.isDirectory()) continue;
      for (const u of fs.readdirSync(path.join(build, pkg.name), { withFileTypes: true })) {
        if (!u.isDirectory()) continue;
        const ud = path.join(build, pkg.name, u.name);
        if (now - lastUse(path.join(ud, 'fingerprint'), true) > maxIdle) {
          rm(ud, st);
        } else {
          st.kept++;
        }
      }
    }
  }

  const inc = path.join(dir, 'incremental');
  if (!fs.existsSync(inc)) return;
  const by = new Map();
  for (const e of fs.readdirSync(inc, { withFileTypes: true })) {
    if (!e.isDirectory()) continue;
    const d = path.join(inc, e.name);
    const k = e.name.replace(/-[^-]+$/, '');
    if (!by.has(k)) by.set(k, []);
    by.get(k).push({ d, t: lastUse(d, false) });
  }
  for (const ds of by.values()) {
    ds.sort((a, b) => b.t - a.t);
    for (const x of ds.slice(1)) {
      if (now - x.t > maxIdle) rm(x.d, st);
    }
  }
}

if (!fs.existsSync(targetDir)) process.exit(0);
if (!atimeOn()) {
  console.log('Ổ tắt ghi giờ đọc tệp: không xóa gì');
  process.exit(1);
}

const now = Date.now();
const st = { removed: 0, kept: 0, bytes: 0, failed: 0 };
const profiles = [];

for (const e of fs.readdirSync(targetDir, { withFileTypes: true })) {
  if (!e.isDirectory()) continue;
  const d = path.join(targetDir, e.name);
  if (fs.existsSync(path.join(d, 'build')) || fs.existsSync(path.join(d, 'incremental'))) {
    profiles.push(d);
    continue;
  }
  for (const s of fs.readdirSync(d, { withFileTypes: true })) {
    // target/<tên>/<hồ sơ>/build
    if (s.isDirectory() && fs.existsSync(path.join(d, s.name, 'build'))) {
      profiles.push(path.join(d, s.name));
    }
  }
}

for (const p of profiles) sweepProfile(p, now, st);

console.log(
  `${dryRun ? 'Sẽ xóa' : 'Đã xóa'} ${st.removed} bản không dùng quá ${days} ngày, ` +
    `${(st.bytes / 2 ** 30).toFixed(1)} GB; giữ ${st.kept} bản` +
    (st.failed ? `; ${st.failed} chỗ lỗi` : '')
);
process.exitCode = st.failed ? 1 : 0;
