# Connect the official Zed extension to `blood lsp`

The official Blood extension already handles syntax highlighting, bracket
matching, indentation, and the outline with Anomaly's Tree-sitter grammar.
Opening the same project in an editor that starts `blood lsp` also gives
compiler diagnostics, hover, and go-to-definition. Zed's Blood extension
doesn't currently start that server.

## Proposed behavior

Register a server named `blood` for the existing `Blood` language. Use the
worktree's `blood` executable and environment to launch `blood lsp` over
stdio. Respect an explicit Zed binary override. If Blood isn't installed,
show a message pointing to the Blood installer and keep syntax highlighting
available. The adapter should use the compiler the user already installed.

Zed's documented integration uses a small Rust adapter implementing
`language_server_command`. Anomaly's repository confines Rust to specific
benchmark directories. The maintainers need to choose where the adapter
lives or approve a narrowly scoped exception for `editors/zed/`.

## Acceptance checks

- In a Blood project, opening a `.blood` file starts `blood lsp` once for the
  worktree. Hover and go-to-definition work across files.
- A type error appears in the buffer and clears after the error is fixed.
- The configured binary override works when Blood isn't on PATH.
- Without a usable compiler, Zed reports how to configure one and continues
  to highlight Blood syntax.

## References

- [Blood's editor documentation](https://github.com/anomalyco/blood/blob/v0.0.19/editors/README.md#zed)
- [Blood's repository instructions](https://github.com/anomalyco/blood/blob/dev/AGENTS.md)
- [Zed's language-server extension API](https://zed.dev/docs/extensions/languages#language-servers)
