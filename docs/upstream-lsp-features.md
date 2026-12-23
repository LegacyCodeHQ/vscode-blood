# Add find references and completion to `blood lsp`

The compiler-backed server already resolves symbols for hover and
go-to-definition. Find references and completion would make it more useful
while editing Blood in VS Code and Zed. They would also let editor clients
retire their separate symbol resolvers.

## Reproduce on Blood v0.0.19

Create a directory with these two files.

`package.blood`

```blood
Package { name: "demo" }
```

`demo.blood`

```blood
pub fn target() -> u64 { 42 }
pub fn caller() -> u64 { target() }
```

Start `blood lsp`, initialize with the directory's file URI as the root, and
send `textDocument/didOpen` for `demo.blood`. Send the requests below at
line 1, character 26, using zero-based positions. For references, set
`context.includeDeclaration` to `false`. Semantic tokens require only
`textDocument`.

| Request | Observed on `0.0.19` (`54f5e63e`) |
| --- | --- |
| `textDocument/definition` | Returns the declaration on line 0, characters 7–13 |
| `textDocument/references` | Returns JSON-RPC error `-32601` |
| `textDocument/completion` | Returns JSON-RPC error `-32601` |
| `textDocument/documentHighlight` | Returns JSON-RPC error `-32601` |
| `textDocument/semanticTokens/full` | Returns JSON-RPC error `-32601` |

## Find references

Add `textDocument/references` as a standalone change. Resolve the selected
symbol to its compiler definition, then collect locations by that identity.
The current driver records resolved expression targets for open files.
Workspace references also need results from unopened files, so the change
should establish how to obtain their spans without widening the existing
open-file hover and definition path.

The first regression test should find the call in `caller` and include the
declaration only when requested. Add a second file that calls the same
function and leave that file unopened. Also cover a same-spelled local, an
unsaved edit, and position conversion with non-ASCII text before a reference.
Add protocol tests for capability advertisement, malformed parameters, and
cancellation using the existing server request lifecycle.

## Completion

Add `textDocument/completion` in a separate change. Start with visible names
at the cursor and include type or signature details when available. Exercise
local shadowing, prefix matching, and incomplete source typed into an unsaved
buffer. Receiver-aware completion after a dot can follow once the server can
recover the receiver type from incomplete input.

Document highlights and semantic tokens can follow independently. In-file
highlights can reuse reference results once those resolve correctly. VS Code
already has basic coloring through the upstream TextMate grammar.

## Relevant source

- [Protocol types and capabilities](https://github.com/anomalyco/blood/blob/4c5ec4c6f14662c86a9d7994ef4f4786f3eece4a/compiler/lsp/protocol.blood)
- [Request dispatch and cancellation](https://github.com/anomalyco/blood/blob/4c5ec4c6f14662c86a9d7994ef4f4786f3eece4a/compiler/lsp/server.blood)
- [Compiler-backed expression targets](https://github.com/anomalyco/blood/blob/4c5ec4c6f14662c86a9d7994ef4f4786f3eece4a/compiler/drive/lsp/index.blood)
