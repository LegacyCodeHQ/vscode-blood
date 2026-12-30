# Blood for VS Code

A VS Code extension for the [Blood programming language](https://github.com/anomalyco/blood).
Install it from the
[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=legacycodehq.blood)
or [Open VSX](https://open-vsx.org/extension/legacycodehq/blood).

![Thorn's Blood code in VS Code with the Blood extension: syntax colors and the red drop file icon](docs/vscode.png)

## What's here

- [VS Code extension](extensions/vscode/README.md) for navigation, diagnostics,
  quick fixes, Test Explorer, and source debugging.
- [Standalone language server](blood-language-server/README.md), built on
  Anomaly's Tree-sitter grammar and used by default in the extension. It uses
  `blood lsp` for compiler diagnostics and navigation when available. You can
  also select Blood's built-in server as the extension's backend.
- [Invoice demo and screenshots](docs/demo/README.md) for a runnable project
  and examples of the editor features.

For Zed, use [Anomaly's extension](https://github.com/anomalyco/blood/tree/dev/editors/zed).

## Development

Requires [Rust](https://rustup.rs/), [Bun](https://bun.sh/), Node.js 24, and a C
compiler. Run from the repository root.

```sh
bun install
cargo test -p blood-language-server
bun run --cwd extensions/vscode test
```

Use `bun run --cwd extensions/vscode build` to bundle the extension or
`bun run --cwd extensions/vscode package` to build a VSIX. In the Extensions
view, choose **Install from VSIX…** and select the file from
`extensions/vscode/build/`.

To test the VSIX with a standalone server built from the same checkout, run
`cargo build --locked --release -p blood-language-server`. Set
`blood.server.backend` to `standalone` and `blood.server.path` to the absolute
path of `target/release/blood-language-server` (`blood-language-server.exe`
on Windows), then reload the VS Code window. Use the same setting to point to
the executable extracted from a local candidate archive. This selects the
local server even when the VSIX and a published release share a version.

### Blood compatibility

Run [Blood compatibility](https://github.com/LegacyCodeHQ/vscode-blood/actions/workflows/blood-compatibility.yml)
from the Actions tab and enter a published Blood version. The extension
release workflow runs the same check on the packaged VSIX before publishing.
It exercises both server backends in VS Code on macOS ARM64 and reports which
LSP requests each server handles.

To run the check locally, build the server and extension, then use an extracted
Blood release and the VS Code executable inside the app bundle. The check uses
temporary workspaces and editor profiles.

```sh
cargo build --locked -p blood-language-server
bun run --cwd extensions/vscode package
python3 extensions/vscode/test/compatibility/run.py \
  --blood /path/to/extracted/blood \
  --server target/debug/blood-language-server \
  --code "/Applications/Visual Studio Code.app/Contents/MacOS/Code" \
  --vsix /path/to/blood.vsix
```

For the compiler and LSP checks alone, pass `--protocol-only` and omit
`--code` and `--vsix`.

### Releases

The extension and language-server versions track the Blood version used for
compatibility testing. After updating the crate version, run
`bun run --cwd extensions/vscode sync-server-version` to update the pinned
server version. When that pin changes, publish the
`blood-language-server/v<version>` release and verify its binary archives
before releasing the extension.

The `vscode/v<version>` tag must match the version in
`extensions/vscode/package.json`. The release workflow tests the package,
publishes the same VSIX to both stores through trusted publishing, and
attaches it to a GitHub release. The stores read their listing description,
README, and changelog from the package.

## License

This project is licensed under the [Apache License, Version 2.0](LICENSE).

Copyright (c) 2026-present, Legacy Code Headquarters (OPC) Private Limited. All
rights reserved.
