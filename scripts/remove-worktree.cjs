#!/usr/bin/env node
// Safely remove a git worktree on Windows by deleting target/ and node_modules/
// with Node fs.rmSync first (handles paths > 260 chars before git worktree remove).
'use strict';

const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');

const rawTarget = process.argv[2];
if (!rawTarget) {
  console.error('Usage: node scripts/remove-worktree.cjs <worktree-path> [--force]');
  process.exit(1);
}

const force = process.argv.includes('--force');
const wtPath = path.resolve(rawTarget);

for (const heavy of ['target', 'node_modules']) {
  const dir = path.join(wtPath, heavy);
  if (fs.existsSync(dir)) {
    console.log(`Removing ${dir} via Node fs.rmSync...`);
    fs.rmSync(dir, { recursive: true, force: true, maxRetries: 3 });
  }
}

const gitArgs = ['worktree', 'remove'];
if (force) gitArgs.push('--force');
gitArgs.push(wtPath);

console.log(`Running: git ${gitArgs.join(' ')}`);
execFileSync('git', gitArgs, { stdio: 'inherit' });
