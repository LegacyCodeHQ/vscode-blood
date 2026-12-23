# Blood Language Tooling

Editor tooling for the [Blood programming language](https://github.com/anomalyco/blood).

Blood's compiler and first-party editor tooling are now public.
Our maintenance focus is the VS Code extension. It supports the standalone
server and can opt into the compiler's built-in `blood lsp`.

![Thorn's Blood code in VS Code with the Blood extension: syntax colors and the red drop file icon](docs/vscode.png)

## Projects

- [`extensions/vscode/`](extensions/vscode): the maintained VS Code extension.
- [`tree-sitter-blood/`](tree-sitter-blood): the legacy grammar used by the
  standalone server and our Zed extension. Use
  [Anomaly's Tree-sitter grammar](https://github.com/anomalyco/tree-sitter-blood)
  for new integrations.
- [`extensions/zed/blood/`](extensions/zed/blood): our Zed extension during
  the transition to [Anomaly's extension](https://github.com/anomalyco/blood/tree/v0.0.19/editors/zed).
- [`extensions/zed/blood-icon-theme/`](extensions/zed/blood-icon-theme): a Zed
  icon theme with the Blood file icon.
- [`blood-language-server/`](blood-language-server): the standalone server
  used by existing installs.

Local contribution drafts cover
[Zed's compiler-server integration](docs/upstream-zed-lsp.md) and
[references and completion in `blood lsp`](docs/upstream-lsp-features.md).

## Development

Requires [Bun](https://bun.sh/), Node.js, and a C compiler.

```sh
bun install
```

Each project's README describes its own commands.

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
