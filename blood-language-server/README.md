# Blood Language Server

> **Critical fixes only.** Blood's compiler now has its own language server,
> `blood lsp`. This one remains the default in our VS Code extension because it
> also provides completion, find references and semantic colors.

A language server for [Blood](https://github.com/anomalyco/blood), built on the
Tree-sitter grammar in [`tree-sitter-blood/`](../tree-sitter-blood).

It indexes every `.blood` file in the workspace and supports:

- Go to definition: functions, types, constants, services and layers across
  files; methods such as `Teddy.from_strs`; enum variants; service operations;
  and local variables, parameters and pattern bindings.
- Hover: a function's signature, a type or constant's declaration, a local's or
  field's type, and the `///` doc comment above the declaration.
- Find references: every use of a name that resolves to the same declaration,
  across the workspace for top-level names and within scope for locals.
- Document highlight: the uses of the name under the cursor in the current
  file, with its declaration marked as a write.
- Document and workspace symbols: browse declarations in the current file or
  search the workspace by name.
- Folding: collapse multiline delimiter pairs and groups of line comments.
- Compiler diagnostics and navigation: when `blood` is on PATH, run `blood lsp`
  alongside the standalone server to report compiler errors as you edit and
  answer hover and go-to-definition requests. The standalone index still answers
  when the compiler has no result. Set `BLOOD_COMPILER` to use a specific Blood
  executable, or set it to an empty string to disable the integration.
- Completion of names: locals in scope, then every top-level function, type,
  constant, service and layer in the workspace, with signatures and types.
- Completion after a `.`: the fields and methods of a local's declared type,
  following fields through chains such as `vm.heap.`; an enum's variants; a
  service's operations; and a namespace's declarations. Library types such as
  `Vec` are not in the workspace, so they get no suggestions.

Blood has no imports, so names resolve across all files in the workspace.
Members of a local value, such as `vm.heap.objs`, resolve through the declared
types of the local and each field; library types such as `Vec` are not in the
workspace and do not resolve.

## Installation

```sh
cargo install blood-language-server
```

Or download a binary for macOS, Linux or Windows from the repository's GitHub
releases. The VS Code extension downloads it for you.

## Releases

This is a preview, versioned `0.0.x`. One tag, such as
`blood-language-server/v0.0.1`, matching the version in `Cargo.toml`, runs
`.github/workflows/blood-language-server-release.yml`, which tests the server,
builds it for each platform, and then:

- publishes it to crates.io, as the `blood-language-server-crates-io`
  deployment, through trusted publishing
- creates the GitHub pre-release `blood-language-server <version> (preview)`
  with an archive per platform, named `blood-language-server-<target>.tar.gz`
  (`.zip` on Windows)

The VS Code extension downloads the release matching its pinned server version.
After releasing, run `bun run sync-server-version` in `extensions/vscode`, and
release the extension.

## Development

```sh
cargo build -p blood-language-server
cargo test -p blood-language-server
```

`cargo test -p blood-language-server -- --ignored --nocapture` indexes the
sources `bun run coverage` downloads into `tree-sitter-blood/.sources` and reports how
many plain calls resolve.
