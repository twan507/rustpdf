## Summary

<!-- Briefly describe what this PR changes and why. -->

Closes #

## Type of Change

- [ ] Bug fix (non-breaking change that fixes an issue)
- [ ] New feature (non-breaking change that adds functionality)
- [ ] UI / UX polish or localization (i18n)
- [ ] Performance or refactoring
- [ ] Documentation / CI / Build

## Verification & Quality Checklist

Before requesting review, please confirm:

- [ ] `pnpm exec tsc --noEmit` passes with 0 errors
- [ ] `cargo test --workspace -- --nocapture` passes across all 3 crates
- [ ] `pnpm run test:e2e` passes (or new E2E assertions added for new UI flows)
- [ ] **Strict i18n compliance:** All user-facing text is added to both `vi` and `en` in `src/i18n/vi.ts` (0 hardcoded UI strings or Vietnamese diacritics in `src/**/*.tsx`)
- [ ] **Architecture invariants:** Pure Rust + PDFium core (no JS PDF engines), thread-safe `PDFIUM_LOCK` usage, rotation-safe `PageGeometry`, and Undo/Redo snapshot support where applicable
- [ ] Documentation updated (`README.md`, `README.vi.md`, `docs/ARCHITECTURE.md`) if user-facing behavior changed

## Screenshots / Screen Recordings (if UI changed)

<!-- Attach before/after screenshots for Light & Dark themes if applicable. -->
