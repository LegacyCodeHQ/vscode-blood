# Changelog

## 0.0.30

- Added manifest completion and hover for per-target `Ffi.links` settings.
- Test Explorer discovers and runs tests in healthy packages when an unrelated
  package fails to compile, for suites Blood v0.0.29 or newer can scope.
- Verified both language-server backends against Blood v0.0.30. The bundled
  parser and TextMate grammar match v0.0.28.

## 0.0.28

- The standalone server indexes workspaces in the background. Open files get
  semantic highlighting and local navigation during startup, and workspace-wide
  references and rename wait for the index. Closed files use less memory, and
  common-name reference searches are faster.
- The configured Blood compiler can infer unannotated local types for hover,
  member completion, and inlay hints.
- Typing a leading dot offers variants when the context identifies the enum.
- Test Explorer adds optimized, guarded, sanitizer, and multi-seed runs.
  Replay the original or smallest failing input, copy the replay command, and
  preview and apply updates to expected text from failed tests.
- Verified compatibility with Blood v0.0.28. Its editor grammars match v0.0.27.

## 0.0.27

- Added inferred local type hints, call signature help, Go to Type Definition,
  and Go to Implementations. Expanded compiler-validated rename to cover
  shorthand fields, destructuring, and named enum payloads.
- Added Test Explorer profiles for seeded runs, fuzzing, and VM traces.
  Continuous Run uses Blood's reachability results to select tests affected by
  saves. **Blood: Run Tests That Reach This** runs tests that exercise the
  definition under the cursor.
- Added CodeLLDB as an optional program debugger. On Linux x86-64 and ARM64,
  it shows Blood arguments and locals in the Variables pane at a source
  breakpoint. Native test debugging requires a compiler that supports
  `blood test --emit-exe`, which Blood v0.0.27 does not provide.
- Added manifest completion and hover, dependency fetch and lock tasks, and
  quick fixes for missing cached dependencies and stale locks. Library and
  fetched package definitions open in read-only editors when the compiler
  can resolve them.
- Added compiler-backed fixes for missing match arms and initializer fields,
  `.length` to `.len()` edits, and missing `needs` or `fails` clauses.
  Effect propagation previews compiler-validated edits through callers.
- Updated the standalone parser for Blood v0.0.27 and aligned closing braces
  as you type.
