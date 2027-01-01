# Blood Language Server

The VS Code extension uses this server by default for completion, references,
document highlights, and semantic colors. It can use the official `blood lsp`
directly as an alternative. We compare both servers against current Blood
releases and maintain the standalone server while those editing features
remain gaps in the official server.

A language server for [Blood](https://github.com/anomalyco/blood), built on the
[official Anomaly Tree-sitter grammar](vendor/anomaly-blood) from Blood
v0.0.30 at commit `c28f090`. The compatibility suite checks the standalone
server alongside the compiler's server on the released Blood toolchain.

## Workspace indexing

The server scans `.blood` files in the background, skipping hidden
entries, `node_modules`, and `target`. Semantic highlighting and local
navigation are available for open files during startup. Workspace-wide
references, rename, and symbol search wait for the initial scan to finish.

The server keeps source text and syntax trees in memory for open files. For
closed files, it keeps declarations and lookup data and parses a file again
when a request needs its syntax tree. Reference searches look up declarations
by name and skip parsing closed files that cannot contain the selected name.

## Editor features

- Go to definition: functions, types, constants, services and layers across
  files; methods such as `Teddy.from_strs`; enum variants; service operations;
  and local variables, parameters and pattern bindings.
- Hover: a function's signature, a type or constant's declaration, a local's or
  field's type, and the `///` doc comment above the declaration.
  A configured Blood compiler can also infer the type
  of an unannotated local from a generic call. The check runs offline against
  a temporary copy of the workspace.
- Go to Type Definition: jump from a workspace value, field, or call to the
  declaration of its resolved type.
- Inlay hints: show inferred types for simple local bindings whose value is a
  workspace struct literal or a call with a known return type. When Blood is
  configured, one background compiler check can infer additional types in the
  requested range, including the concrete types returned by generic calls.
  The check reads unsaved edits from a temporary workspace.
- Signature help: show a workspace function or method's parameters and select
  the active argument while writing a call.
- Go to implementations: find the concrete types implementing a trait, the
  corresponding trait member bodies, and the layers implementing a service or
  operation.
- Find references: every use of a name that resolves to the same declaration,
  across the workspace for top-level names and within scope for locals.
- Rename Symbol: preview edits to uniquely resolved locals, parameters,
  functions, types, struct fields, enum variants, constants, traits, services,
  layers, and trait or service operations. Field-aware edits expand shorthand
  such as `Pair { value }` when the field or captured local changes. Rename
  also expands shorthand struct patterns when renaming a field, preserving
  the local binding. For an uppercase shorthand field, rename its local
  binding first. Local rename supports shorthand bindings directly in
  `let` and `let assert` destructuring patterns. Uppercase shorthand pattern
  bindings require Blood 0.0.26 or newer. Named enum payload fields can be
  renamed in constructors and patterns such as `Reply.Ok { value }`, and in
  inferred arms such as `.Ok { value }` when matching an explicitly typed local.
  Expanded workspace renames are staged in a temporary
  copy and must pass `blood check` before an edit is returned. The check uses
  the project's existing dependency locks.
- Effect quick fixes: add a missing `needs` or `fails` entry to a top-level
  function. With a Blood compiler configured, preview edits that propagate
  the requirement through callers after validation in a temporary copy.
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
  trait, constant, service and layer in the workspace, with signatures and
  types.
- Completion after a `.`: the fields and methods of a local's declared type,
  following fields through chains such as `vm.heap.`; an enum's variants; a
  service's operations; and a namespace's declarations. Member completion
  can also use the configured compiler's inferred
  type for an unannotated local, including when the buffer ends in a bare
  dot. For a workspace struct such as `Box<Item>`, completion and Go to Type
  Definition substitute explicit named arguments for fields declared directly
  as a type parameter. Nested type substitutions and compiler-wide type
  inference are outside this support.
- Leading-dot enum completion suggests variants when a return type, an
  annotated binding, or a match subject identifies a unique workspace enum.
- Trait methods on concrete values: completion includes instance methods from
  explicit, non-generic workspace impls, with the trait name, call signature,
  and doc comments. Go to Definition on a uniquely matched trait dot call can
  navigate to its implementation body.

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

The crate version tracks the public Blood release used for compatibility testing.
For Blood `v0.0.22`, the crate version is `0.0.22`. A matching tag such as
`blood-language-server/v0.0.22` runs
`.github/workflows/blood-language-server-release.yml`, which tests the server,
builds it for each platform, and then:

- publishes it to crates.io, as the `blood-language-server-crates-io`
  deployment, through trusted publishing
- creates the GitHub pre-release `blood-language-server <version> (preview)`
  with an archive per platform, named `blood-language-server-<target>.tar.gz`
  (`.zip` on Windows)

The VS Code extension downloads the release matching its pinned server version.
Keep the crate version and the extension's pinned server version in sync when
preparing a release. Run `bun run sync-server-version` in `extensions/vscode`
after bumping the crate version. Wait for the crate and the GitHub binaries
to be available, then verify the extension downloads the new binary before
releasing the extension.

## Development

```sh
cargo build -p blood-language-server
cargo test -p blood-language-server
```

The optional tests for the original Thorn and Psychoscript corpus require
`BLOOD_LEGACY_TEST_SOURCES` to point to the folder containing those two
checkouts. Run them with
`cargo test -p blood-language-server -- --ignored --nocapture`.
