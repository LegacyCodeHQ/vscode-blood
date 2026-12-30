# Blood for VS Code

Write [Blood](https://blood-lang.org/) with compiler diagnostics as you type,
code completion, and cross-file navigation in VS Code.

- Jump to a definition or a value's type definition, find references, and
  inspect signatures and docs on hover.
- Find trait implementations and the layers that implement services and their
  operations.
- Complete names and members of types defined in your workspace with the
  standalone language server.
- See inferred workspace types beside unannotated local bindings.
- Inspect function parameters and the active argument while writing a call.
- Catch compiler errors as you edit when the Blood compiler is installed.
- Run tests from Test Explorer, apply lint quick fixes, and debug Blood
  programs with source breakpoints on macOS and Linux.
- Browse document and workspace symbols, fold code, and get syntax highlighting
  as soon as you open a `.blood` file.

Basic syntax highlighting is available with either server or with no server
running. The extension bundles Anomaly's
[TextMate grammar from Blood v0.0.24](https://github.com/anomalyco/blood/tree/v0.0.24/editors/textmate)
under its [MIT license](syntaxes/LICENSE). The grammar is byte-identical in
Blood v0.0.25. When updating it, copy the upstream grammar and associated license
together and update the version linked here.

## Language server

The default standalone server uses `blood lsp` for compiler diagnostics,
hover, and go-to-definition when Blood is installed on PATH. It falls back to
its own index for navigation and continues to provide completion, references,
document highlights, and semantic tokens. Set `blood.compiler.path` or
`BLOOD_COMPILER` in the VS Code process environment to choose the Blood
executable. An empty `BLOOD_COMPILER` disables compiler integration when
`blood.compiler.path` is unset.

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

## Testing

Open a Blood project and use the **Testing** view or gutter icons to run
individual tests, files, or the project suite. The extension runs the
compiler on saved sources. Select **Replay Blood failure** to rerun a failed
case when Blood returned a replay token. Set `blood.compiler.path` if Blood
is installed somewhere outside PATH.

Use **Run Blood tests with seed** to reproduce a test with a specific integer
seed. **Fuzz Blood tests** searches eligible tape-based tests with a candidate
count or a time budget such as `30s` per test.
Turn on **Continuous Run** in Testing to rerun selected tests that can reach
the saved Blood files, including through indirect calls. Saves that leave
Blood's evaluated project unchanged skip the run. If Blood cannot determine
reachability, Continuous Run tries all selected tests in the affected project.
To run only the tests that exercise a definition, put the cursor inside it and
choose **Blood: Run Tests That Reach This** from the editor context menu or
Command Palette. Blood includes tests that reach the definition through other
calls.
**Trace Blood test** displays VM events and any available stack frames in
Test Results. **Trace Blood failure** runs the trace using the failure's
recorded replay token.

When the configured compiler supports `blood test --emit-exe`, choose
**Debug Blood Test** for a single native test in the Testing view. Set
breakpoints in the test's source before starting. Enter a seed for seeded
tests. VM-only tests and tests that use a tape can use the trace profiles.

## Lint and quick fixes

Run **Blood: Lint Current File** to see lint findings in Problems, or enable
`blood.lint.onSave`. Use the editor's Quick Fix menu to remove redundant
clones or replace retired `.copy()` calls. When Blood reports an unknown
`.length` field and suggests `.len()`, the Quick Fix menu can apply that edit
to the current buffer.

When Blood names the uncovered cases in a non-exhaustive `match`, **Add
missing match arms** can scaffold those cases. Replace the typed holes with
the expression each arm should evaluate.

**Add missing field** inserts a typed hole for the required field Blood
reports in a braced struct or enum initializer. Fill the hole and use the
Quick Fix again if Blood reports another required field.

With the standalone server and a Blood compiler configured, the Quick Fix
menu can add a missing `needs` or `fails` entry to an ordinary top-level
function. Choose **Propagate … to callers** to preview the edits across files.
Blood validates the full edit in a temporary copy before offering it. Callers
that already provide the service or catch the failure need no changes.

To upgrade a Blood project from 0.0.23, update its dependencies with Blood
0.0.24, then preview source changes with
`blood rewrite --to 0.0.24 --from 0.0.23`. See the
[Blood 0.0.24 upgrade notes](https://github.com/anomalyco/blood/releases/tag/v0.0.24#upgrade)
for how to apply the migration.

## Library source

Use **Go to Definition** on a qualified standard library symbol such as
`std.json.encode`. If the configured compiler can resolve it, VS Code opens
the declaration in a read-only editor.

Go to Definition also opens compiler-resolved source files from fetched
packages in a read-only editor. It uses the compiler's existing package cache.

## Package and workspace manifests

Use completion in `package.blood` or `workspace.blood` to see available
fields, and hover over a field name to read its description.

Open **Quick Fix** in the saved manifest or lockfile when Blood reports a
missing cached dependency or a lockfile that no longer matches the manifest.
Choose **Fetch dependencies** or **Refresh dependency lock** to run the repair
task for that project. Inspecting quick fixes uses a frozen compiler check.

Use **Tasks: Run Task** and choose **Blood: Fetch dependencies** to populate
the package cache from the lockfile, or **Blood: Refresh dependency lock**
after saving dependency changes to the manifest.

## Save and rename

**Blood: Save Project** saves edited Blood files in the active project.
With the standalone server, use **Rename Symbol** (F2) on uniquely resolved
locals, functions, types, struct fields, enum variants, constants, traits,
services, layers, and trait or service operations. Field rename safely expands
shorthand initializers when the field label or captured local changes. Expanded
workspace renames require the Blood compiler: the server applies them to a
temporary copy and returns the edit only when `blood check` succeeds. It refuses
ambiguous references, conflicting names, and edits outside the workspace folder.

## Debugging

Open a runnable Blood package on macOS or Linux. Set a line breakpoint in the
gutter of a `.blood` file, then choose **Debug Blood program** in Run and Debug.
The extension builds the program with `blood build --dev --symbols`.

On Linux, install and enable the [CodeLLDB extension](https://marketplace.visualstudio.com/items?itemName=vadimcn.vscode-lldb)
and set `"blood.debug.adapter": "codelldb"` to see Blood arguments and locals
in the Variables pane. The default adapter is `lldb-dap`. Set
`blood.debug.adapterPath` if `lldb-dap` is outside PATH and Xcode's toolchain.

## Tasks and snippets

Use **Tasks: Run Task** for Blood check, build, run, test, and lint tasks
discovered from workspace packages. **Blood: Run Project** saves open files
and starts the active project's entry point in a terminal.

Blood snippets are available from **Insert Snippet** or completion for
namespaces, functions, tests, types, services, and match expressions.
With **Editor: Format On Type** enabled for Blood, typing a closing brace
at the start of a line aligns it with its opening line.

## Development

```sh
bun run build   # bundle src/extension.ts into dist/extension.js
bun run test    # type-check and test the manifest
bun run package # build build/blood-<version>.vsix
```

`bun run package` builds `build/blood-<version>.vsix`. Install it from
VS Code's Extensions view: **…** → **Install from VSIX…**.

## Releases

When changing the bundled server version, publish its
`blood-language-server/v<version>` release and wait for the binary archives
before pushing the extension tag.

The extension's version matches the Blood release it bundles the grammar from
and is tested with. Pushing a tag such as `vscode/v0.0.24`, matching the version in
`package.json`, runs `.github/workflows/vscode-release.yml`. It tests and
packages the extension, publishes the package to the VS Code Marketplace as the
`vscode-marketplace` deployment, through the publisher's Trusted Publishing
policy `blood-vscode-release`, and to Open VSX as the `open-vsx` deployment, through
its trusted publisher. It then attaches the package to a GitHub release.

### Blood compatibility check

Run [Blood compatibility](../../.github/workflows/blood-compatibility.yml) from
the repository's Actions tab and enter a published Blood version such as
`0.0.24`. The extension release workflow also runs this check on the packaged
VSIX before publishing. It tests both backends on macOS arm64 for cross-file
definition, hover, and live compiler diagnostics, and reports which server
handles editing requests, including completion, inlay hints, signature help,
type definitions, implementations, and rename.
If upstream adds one of these features, the report records it and the check
continues.

To run the same check locally, build the server and VSIX, then pass the paths
to those artifacts, an extracted Blood release, and the VS Code executable
inside the app bundle. The test creates temporary workspaces and editor profiles.

```sh
cargo build --locked -p blood-language-server
bun run --cwd extensions/vscode package
python3 extensions/vscode/test/compatibility/run.py \
  --blood /path/to/extracted/blood \
  --server target/debug/blood-language-server \
  --code "/Applications/Visual Studio Code.app/Contents/MacOS/Code" \
  --vsix extensions/vscode/build/blood-0.0.24.vsix
```
