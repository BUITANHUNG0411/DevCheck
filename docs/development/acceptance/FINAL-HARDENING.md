# Final hardening work package — BL-077, BL-059 (frozen acceptance)

Source: `docs/development/BACKLOG.md` rows BL-077 and BL-059. Written by the supervisor before
coding; do not edit to make a candidate pass.

## Items

- **P1 (BL-077) Headers only inside a git section.** `check_patch`
  (`crates/app-core/src/headless/patch.rs`) refuses any `index`, `---`, `+++`, `new file mode`
  or hunk line that appears before the first `diff --git` header, so an old-style (non-git)
  diff section cannot precede a git section.
- **P2 (BL-077) Header paths match.** Within a section, `---` must be `--- a/<path>` or
  `--- /dev/null`, and `+++` must be `+++ b/<path>`, where `<path>` is the section's
  `diff --git` path; anything else is refused.
- **P3 (BL-077) Tests.** A mixed-format patch whose old-style section would create
  `.gitattributes` is refused; mismatched `---`/`+++` paths are refused; every existing patch
  test still passes; each new test fails when its check is reverted.
- **P4 (BL-059) Plugin ELF dependencies.** `tools/devdeck_verify/task-026.py`
  `verify_dependencies` also checks the packaged `libgsttauriasset.so`'s ELF requirements
  (`elfdeps --requires`) are covered by declared packages; unit test; the RPM verifier passes
  on the host.
- **P5 No regression.** Workspace fmt, clippy, tests, desktop tests, verifier unit tests and
  native `task-024-native.py all` pass; no IPC, schema or crate change.
