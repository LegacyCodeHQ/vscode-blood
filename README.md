# Blood for VS Code

A VS Code extension for the [Blood programming language](https://github.com/anomalyco/blood).
Install it from the
[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=legacycodehq.blood)
or [Open VSX](https://open-vsx.org/extension/legacycodehq/blood).

![Thorn's Blood code in VS Code with the Blood extension: syntax colors and the red drop file icon](docs/vscode.png)

## Projects

- [`extensions/vscode/`](extensions/vscode): the VS Code extension, which this
  repository maintains. It uses the standalone server by default and can use the
  compiler's built-in `blood lsp` instead.
- [`blood-language-server/`](blood-language-server): the standalone server. It
  gets critical fixes only.
- [`tree-sitter-blood/`](tree-sitter-blood): the grammar the standalone server
  uses. It is no longer maintained; use
  [Anomaly's Tree-sitter grammar](https://github.com/anomalyco/tree-sitter-blood).

For Zed, use [Anomaly's extension](https://github.com/anomalyco/blood/tree/dev/editors/zed).

## Development

Requires [Bun](https://bun.sh/), Node.js, and a C compiler.

```sh
bun install
```

Each project's README describes its own commands.

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
