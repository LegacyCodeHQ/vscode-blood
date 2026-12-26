# Agent Instructions

This repository maintains the Rust language server in `blood-language-server/`
and the extension in `extensions/vscode/`.

The source of truth for Blood syntax is the lexer, parser, and tests in
`anomalyco/blood`. Other languages share the name Blood. Use the tagged compiler
source and its tests, especially when changing how the language server
interprets a syntax tree.

The server vendors Anomaly's Tree-sitter parser. For upstream updates, follow
[blood-language-server/vendor/anomaly-blood/README.md](blood-language-server/vendor/anomaly-blood/README.md).
Verify the tree shapes used by navigation and completion, and check that the
highlight query compiles against the updated parser.

Run the server tests with `cargo test -p blood-language-server`. Run the
extension tests with `bun run test` from `extensions/vscode/`.
