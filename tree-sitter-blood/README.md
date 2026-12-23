# Tree-sitter Blood

A [Tree-sitter](https://tree-sitter.github.io/tree-sitter/) grammar for the
[Blood programming language](https://github.com/anomalyco/blood).

> **Legacy grammar.** Use
> [Anomaly's official Tree-sitter grammar](https://github.com/anomalyco/tree-sitter-blood)
> for new integrations. This grammar stays in the repository while the
> standalone server and existing Zed extension depend on it.

## Installation

For Node:

```sh
npm install tree-sitter @legacycodehq/tree-sitter-blood
```

For Rust:

```sh
cargo add tree-sitter tree-sitter-blood
```

For Go:

```sh
go get github.com/LegacyCodeHQ/tree-sitter-blood/tree-sitter-blood
```

## Target

Blood 0.0.2, as written in code built with that compiler:

- [anomalyco/thorn](https://github.com/anomalyco/thorn) at `e651075`
- [anomalyco/psychoscript](https://github.com/anomalyco/psychoscript) at
  `b0457eb`, the commit thorn pins, including `blood/ARCHITECTURE.md`

These sources describe the syntax targeted by this grammar. The compiler and
first-party editor tooling are available in [Blood v0.0.19](https://github.com/anomalyco/blood/releases/tag/v0.0.19).

## To revisit when the compiler ships

These choices are not settled by the sources:

- Node names for `assert` and `fail`. `assert` needs the `std.test.Asserts`
  service, so it may be a library operation rather than built-in syntax.
  `assert_expression` and `fail_expression` are placeholders.
- Precedence of `&`, `^` and `|` against comparisons, and of `??`. The sources
  always parenthesize these mixes; the grammar follows Rust, with `??` loosest
  and right-associative.
- Where `requires` goes relative to `needs` and `fails`. The sources never
  combine them.
- Newlines. A `(`, `[`, `<` or `.` that touches the previous token continues an
  expression; one after whitespace starts something new. Every case in the
  sources follows this, but the real rule may differ.
- `recur(…)` inside `loop (…)` parses as an ordinary call.

## Releases

One tag, such as `tree-sitter-blood/v0.0.2`, releases the grammar everywhere
from the same commit. It runs `.github/workflows/tree-sitter-blood-release.yml`,
which checks the tag matches the version in `package.json`, `tree-sitter.json`
and `Cargo.toml`, runs the tests, and then:

- publishes to npm with provenance, as the `tree-sitter-blood-npm` deployment
- publishes to crates.io, as the `tree-sitter-blood-crates-io` deployment
- serves as the Go module's version: Go reads versions from tags named after
  the module's folder
- creates the GitHub release `tree-sitter-blood <version>`

npm and crates.io trust that workflow by name, so no tokens are stored.
Versions with a suffix, such as `0.0.3-alpha.0`, publish under npm's `next` tag
and as a GitHub prerelease.

0.0.1 was published to npm only, under the earlier tag `tree-sitter-blood-v0.0.1`.

## Development

Requires [Bun](https://bun.sh/), Node.js, and a C compiler.

```sh
bun install
bun run generate
bun run test
```

`bun run coverage` parses every `.blood` file in the target sources. It reports
how many parse without errors and what share of their code the grammar
recognizes. Add `--files` to list each file. The sources are cloned into
`.sources/`.

`bun run roundtrip` rebuilds every file from the leaves of its parse tree and
fails if any text falls outside a token or the tree has ERROR or MISSING nodes.
Rebuild the Node binding first with `npx node-gyp rebuild`.

`bun run highlight-coverage` runs `queries/highlights.scm` over the same files
and lists any tokens left without a highlight.

`bun run tree-checks` searches the same parse trees for shapes that only a wrong
reading produces, such as a call on the result of `is`.

The Rust and Go bindings are tested with `cargo test` and `go test ./...`.
Run the commands above from this directory.
See [AGENTS.md](../AGENTS.md) before changing the grammar.

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
