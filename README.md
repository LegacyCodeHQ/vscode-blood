# Blood for VS Code

A VS Code extension for the [Blood programming language](https://github.com/anomalyco/blood).
Install it from the
[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=legacycodehq.blood)
or [Open VSX](https://open-vsx.org/extension/legacycodehq/blood).

![Thorn's Blood code in VS Code with the Blood extension: syntax colors and the red drop file icon](docs/vscode.png)

## What's here

This repository maintains the VS Code extension, in
[`extensions/vscode/`](extensions/vscode).

Two older projects remain because the extension still depends on them:

- [`blood-language-server/`](blood-language-server): the language server the
  extension runs by default. It gets critical fixes only. The extension can use
  the compiler's built-in `blood lsp` instead.
- [`tree-sitter-blood/`](tree-sitter-blood): the grammar that server is built
  on. It is no longer maintained. Use
  [Anomaly's Tree-sitter grammar](https://github.com/anomalyco/tree-sitter-blood)
  instead.

For Zed, use [Anomaly's extension](https://github.com/anomalyco/blood/tree/dev/editors/zed).

## Development

Requires [Bun](https://bun.sh/), Node.js, and a C compiler.

```sh
bun install
```

Each project's README describes its own commands.

## License

This project is licensed under the [Apache License, Version 2.0](LICENSE).

Copyright (c) 2026-present, Legacy Code Headquarters (OPC) Private Limited. All
rights reserved.
