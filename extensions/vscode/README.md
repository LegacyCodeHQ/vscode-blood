# Blood for VS Code

Language support for [Blood](https://blood-lang.org/) in VS Code.

For `.blood` files, the extension provides:

- go-to-definition, find references, highlighting a symbol's uses, hover and
  completion, through `blood-language-server`
- bracket matching, comment toggling and a file icon

Syntax colors will come from the language server's semantic tokens, since VS
Code does not use Tree-sitter grammars.

## Language server

To try the compiler's built-in server, install Blood, set
`blood.server.backend` to `compiler`, and reload the VS Code window. The
extension launches `blood lsp` using Blood on PATH or the executable you set
in `blood.server.path`. Blood v0.0.19 provides diagnostics, hover,
go-to-definition, symbols, and folding. Completion, references, document
highlights, and semantic syntax colors depend on the selected server.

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

Pushing a tag such as `vscode/v0.0.1`, matching the version in
`package.json`, runs `.github/workflows/vscode-release.yml`. It tests and
packages the extension, publishes the package to the VS Code Marketplace as the
`vscode-marketplace` deployment, through the publisher's Trusted Publishing
policy `vscode-release`, and attaches it to a GitHub release.
