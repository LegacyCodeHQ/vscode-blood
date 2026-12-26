# Blood for VS Code

Language support for [Blood](https://blood-lang.org/) in VS Code.

For `.blood` files, the extension provides:

- go-to-definition, find references, highlighting a symbol's uses, hover,
  completion, symbols, and folding through `blood-language-server`
- syntax highlighting, bracket matching, comment toggling and a file icon

Basic syntax highlighting is available with either server or with no server
running. The extension bundles Anomaly's
[TextMate grammar from Blood v0.0.23](https://github.com/anomalyco/blood/tree/v0.0.23/editors/textmate)
under its [MIT license](syntaxes/LICENSE). When updating it, copy the upstream
grammar and associated license together and update the version linked here.

## Language server

The default standalone server uses `blood lsp` for compiler diagnostics,
hover, and go-to-definition when Blood is installed on PATH. It falls back to
its own index for navigation and continues to provide completion, references,
document highlights, and semantic tokens. Set `BLOOD_COMPILER` in the VS Code
process environment to choose the Blood executable, or set it to an empty
string to disable compiler integration.

To run only the compiler's built-in server, set `blood.server.backend` to
`compiler` and reload the VS Code window. The extension launches `blood lsp`
using Blood on PATH or the executable you set in `blood.server.path`.

By default the extension starts `blood-language-server` from the `blood.server.path`
setting, else from your PATH. Otherwise it downloads the server for your
platform once, from the GitHub release tagged
`blood-language-server/v<version>`, into the extension's storage, and removes
servers of other versions. The version is `SERVER_VERSION` in `src/server.ts`;
`bun run sync-server-version` sets it from `blood-language-server/Cargo.toml`,
and `bun run test` fails when the two differ.

## Development

```sh
bun run build   # bundle src/extension.ts into dist/extension.js
bun run test    # type-check and test the manifest
bun run package # build build/blood-<version>.vsix
```

`bun run package` builds `build/blood-<version>.vsix`. Install it from
VS Code's Extensions view: **…** → **Install from VSIX…**.

## Releases

The extension's version matches the Blood release it bundles the grammar from
and is tested with. Pushing a tag such as `vscode/v0.0.23`, matching the version in
`package.json`, runs `.github/workflows/vscode-release.yml`. It tests and
packages the extension, publishes the package to the VS Code Marketplace as the
`vscode-marketplace` deployment, through the publisher's Trusted Publishing
policy `blood-vscode-release`, and to Open VSX as the `open-vsx` deployment, through
its trusted publisher. It then attaches the package to a GitHub release.
