# Agent & Build Hygiene Guidelines (RustPDF)

## Disk Space & Cargo `target/` Hygiene

- **Measure disk usage with PowerShell or Windows Explorer only — NEVER run `du` from Git Bash / MSYS.**
  `du` reads file headers across the tree and updates NTFS `atime`, which prevents the sweep script from detecting stale build artifacts.
  ```powershell
  (Get-ChildItem target -Recurse -File | Measure-Object Length -Sum).Sum / 1GB
  ```
- **Automatic cleanup (`target-sweep.cjs`):**
  - `pnpm run test:rust`, both end-to-end test commands and `scripts/build-release.ps1` run the sweep, which takes about a second. Prefer `pnpm run test:rust` over a bare `cargo test --workspace` so that it is not skipped.
  - Antigravity runs `scripts/session-start-sweep.cjs` via `.agents/hooks.json` (`SessionStart`, throttled once every 20 hours, logging to `target/.sweep-last.log`).
  - Manual sweep / preview:
    ```powershell
    node scripts/target-sweep.cjs --dry-run
    pnpm run sweep:target
    ```
  - Never run `cargo clean` blindly on `target/`; rely on `atime`-based sweeping instead. It keeps the newest build of each of our own crates, drops dependencies last used more than `--days` (default 3) before the most recent build, and then removes the least recently used variants while more than `--max-gb` (default 10) is left, except those used within 4 hours of the most recent build. Installers in `bundle/` are never touched.
- **Avoid build bloat at the source:**
  - Keep the reduced debug info in the root `Cargo.toml` (`[profile.dev]` has none; panics still name their file and line). For a debugger session or full backtraces, build with `--profile debugging` and delete `target/debugging` afterwards.
  - Do not write test output, sample files or rendered pages into `target/`; use a folder outside the repository and delete it when the work is done.
  - Keep `crate-type = ["cdylib", "rlib"]` in `src-tauri/Cargo.toml` (desktop Windows builds do not use `staticlib`, which previously emitted ~1 GB `rustpdf_lib.lib` artifacts per variant).
  - Use `--workspace` consistently for daily `cargo test` and `cargo clippy` checks; avoid unnecessary `-p <crate>` runs that generate duplicate feature-unification hashes.
  - Never set `CARGO_TARGET_DIR` inside `target/` for temporary builds (if needed, use a temp path outside the workspace and delete it immediately after).
- **Safe Git worktree removal on Windows:**
  Always delete `target/` and `node_modules/` with Node `fs.rmSync` (handles paths > 260 characters) before calling `git worktree remove`:
  ```powershell
  node scripts/remove-worktree.cjs <worktree-path>
  ```
- **Memory & test concurrency:**
  - Do not run `pnpm run test:e2e` concurrently with `cargo test --workspace`.
  - On lower-RAM machines, constrain Cargo parallelism (`cargo test --workspace -j 2`, or `[build] jobs = 2` in local `.cargo/config.toml`).
  - Capture long test logs to a scratch file and inspect `test result` summaries instead of flooding agent context.

## Displayed Text

- Text people read (UI strings, dialogs, tooltips, installer, exported files, README) must not use angle quotation marks (U+00AB, U+00BB, U+2039, U+203A) or doubled angle brackets. Rephrase so that no quotes are needed, write button and file names as they appear, or use curly quotes “ ”.
- `node --test scripts/test-ui-text.mjs` checks this and runs in CI. Code that handles PDF characters or PDF syntax is exempt.
