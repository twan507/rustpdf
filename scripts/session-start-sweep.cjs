#!/usr/bin/env node
// Antigravity SessionStart hook: triggers background target-sweep once every 20h.
'use strict';

const fs = require('fs');
const path = require('path');
const { spawn } = require('child_process');

const ROOT = path.resolve(__dirname, '..');
const target = path.join(ROOT, 'target');
const log = path.join(target, '.sweep-last.log');

try {
  if (fs.existsSync(target)) {
    let fresh = false;
    try {
      fresh = Date.now() - fs.statSync(log).mtimeMs < 20 * 3600 * 1000;
    } catch {}
    if (!fresh) {
      const fd = fs.openSync(log, 'w');
      try {
        spawn(process.execPath, [path.join(ROOT, 'scripts', 'target-sweep.cjs')], {
          cwd: ROOT,
          detached: true,
          stdio: ['ignore', fd, fd],
          windowsHide: true,
        }).unref();
      } finally {
        fs.closeSync(fd);
      }
    }
  }
} catch {
  // Never block SessionStart on sweep failure
}

// Antigravity hooks parse strict camelCase JSON on stdout
process.stdout.write('{}\n');
