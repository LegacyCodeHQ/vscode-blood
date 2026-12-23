# Agent Instructions

This repository holds Blood language tooling, one project per folder:

- `tree-sitter-blood/`: the Tree-sitter grammar, published to npm as
  `@legacycodehq/tree-sitter-blood`. Run its commands from there.
- `blood-language-server/`: the Rust language server.
- `extensions/zed/blood-icon-theme/`: the Zed icon theme with the Blood file icon.
- `extensions/vscode/`: the VS Code extension.

## Before adding syntax

- Do not guess. Blood's compiler is not public yet, so the evidence is code
  built with Blood 0.0.2: the thorn and psychoscript commits listed under Target
  in `tree-sitter-blood/README.md`, and psychoscript's `blood/ARCHITECTURE.md`.
  Add syntax only when that code uses it. Marketing pages are not a reference.
- The target is `anomalyco/blood`. Other languages share the name, including
  `jkindrix/blood`; do not use their grammars or examples.
- When a choice is not settled by the evidence, add it to "To revisit when the
  compiler ships" in `tree-sitter-blood/README.md`.

## Adding syntax

1. Find the smallest real example in the evidence.
2. Add it to `tree-sitter-blood/test/corpus/` with the expected tree, and see
   the test fail.
3. Make the smallest change to `tree-sitter-blood/grammar.js` that passes.
4. Run `bun run generate` and `bun run test`.
5. Check the real sources still parse right:
   - `bun run coverage`: every file parses cleanly
   - `bun run roundtrip`: every file rebuilds from its tree
   - `bun run tree-checks`: no tree has a known wrong shape
6. Give new nodes highlights in `tree-sitter-blood/queries/highlights.scm`,
   and check them with `bun run highlight-coverage`.
7. Commit the grammar, tests, and generated files in `tree-sitter-blood/src/`
   together, one syntax feature per commit, using Conventional Commits.

Resolve ambiguities with narrow precedence or conflicts. Add an external scanner
only when the grammar DSL cannot express a rule.

## Releasing the grammar

1. Set the same version in `tree-sitter-blood/package.json`,
   `tree-sitter-blood/tree-sitter.json` and `tree-sitter-blood/Cargo.toml`, then
   run `bun run generate`, since the parser embeds the version.
2. Push `main` and wait for the `tree-sitter-blood` CI job to pass.
3. Push a tag `tree-sitter-blood/v<version>`. The `tree-sitter-blood-release.yml`
   workflow publishes to npm and crates.io, as the `tree-sitter-blood-npm` and
   `tree-sitter-blood-crates-io` deployments, and creates the GitHub release.
   The tag itself is the Go module's version, so never move or delete it. npm
   and crates.io trust that workflow file and those environments by name;
   renaming either breaks publishing until the registries are updated.

## When Blood's compiler is released

1. Find the lexer, parser, and any grammar document in the compiler source.
2. Settle each item under "To revisit when the compiler ships".
3. Compare results with the real parser over Blood's own source files.
