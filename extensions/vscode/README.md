# Blood for VS Code

Write [Blood](https://blood-lang.org/) with live compiler diagnostics,
completion, and cross-file navigation. Run tests in Test Explorer and debug
Blood programs with source breakpoints on macOS and Linux.

- Jump to definitions, type definitions, and implementations. Find references,
  rename symbols across files, and see signatures and inferred local types.
- Run, seed, fuzz, trace, and replay tests. Rerun tests affected by a save or
  select the tests that reach a definition.
- Apply compiler and lint quick fixes, complete manifest fields, and fetch
  dependencies from VS Code.

[See the extension in action](https://github.com/LegacyCodeHQ/vscode-blood/tree/main/docs/demo/screenshots).

## Getting started

1. Use VS Code 1.91 or newer. Install the extension from the
   [VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=legacycodehq.blood)
   or [Open VSX](https://open-vsx.org/extension/legacycodehq/blood).
2. [Install Blood](https://github.com/anomalyco/blood#get-started) for compiler
   diagnostics, tests, lint, project tasks, and debugging. Set
   `blood.compiler.path` if `blood` is outside PATH.
3. Open the folder containing `package.blood` or `workspace.blood`. Trust the
   workspace before running project commands, tests, or the debugger.

Syntax highlighting, bracket matching, and snippets are available without the
compiler. The extension bundles Anomaly's
[TextMate grammar from Blood v0.0.30](https://github.com/anomalyco/blood/tree/v0.0.30/editors/textmate)
under its [MIT license](https://github.com/LegacyCodeHQ/vscode-blood/blob/main/extensions/vscode/syntaxes/LICENSE).
The grammar is byte-for-byte identical to Blood v0.0.24. The standalone
server uses the separate upstream Tree-sitter grammar.

## Language server

The default standalone server provides completion, references, semantic
highlighting, inlay hints, signature help, and rename. It uses the Blood
compiler for live diagnostics and to supplement hover and Go to Definition.
Set `blood.compiler.path` or the `BLOOD_COMPILER` environment variable to
choose the compiler. An empty `BLOOD_COMPILER` disables compiler integration
for the standalone server when `blood.compiler.path` is unset.

The extension uses `blood.server.path` or looks for `blood-language-server` on
PATH. On supported platforms it downloads the pinned server from GitHub if
neither is available. Set `blood.server.backend` to `compiler` and reload the
window to use Blood's built-in `blood lsp` directly. In that mode,
`blood.server.path` can point to the Blood compiler.

The standalone server indexes the workspace in the background. Open files get
semantic highlighting and local navigation while the initial scan runs.
Workspace-wide references and rename wait for that scan to finish. The server
also uses the configured compiler to infer local types from generic
calls for hover, inlay hints, and member completion. Type a leading dot to
see variants when the surrounding code identifies a workspace enum.

## Testing

Open a Blood project and use the **Testing** view or gutter icons to run
individual tests, files, or the project suite. The extension runs the
compiler on saved sources. Select **Replay Blood failure** to rerun the
original failing input, or **Replay Smallest Failing Input** to use the
reduced input if Blood found one. Set `blood.compiler.path` if Blood is
installed somewhere outside PATH.
To reproduce a failure in a terminal, right-click the test in Test Explorer
and choose **Copy Replay Command**. If Blood found a smaller input, choose
which case to copy. Run the command from the test's project folder using the
same Blood toolchain. On Windows the command is quoted for PowerShell.

With Blood v0.0.29 or newer, Test Explorer can run a selected package's tests
even if an unrelated workspace package fails to compile. The selected package
needs a test suite Blood recognizes, such as a `*_tests.blood` file. If
workspace-wide discovery fails, Test Explorer tries to list tests by package.

For a failed `std.test.expect` comparison, right-click the failure message in
Test Results and choose **Update Expected Text**. The extension verifies the
selected test in a temporary project, then shows the source diff. Choose
**Apply Snapshot Update** to save the change and rerun the selected test.

Use **Run Blood tests with seed** to reproduce a test with a specific integer
seed. Use **Run with More Seeds** to run eligible tests with a seed count such
as `200`, starting at zero, or with a range such as `42:200`, starting at 42.
If Blood returns a replay token for a failed seed, choose **Replay Blood
failure** for that test. **Fuzz Blood tests** searches eligible tape-based
tests with a candidate count or a time budget such as `30s` per test.
Choose **Run Optimized** for a release-mode test run or **Run with Guard
Pages** to enable guard-page checks in native tests. Choose **Run with
AddressSanitizer**, **Run with ThreadSanitizer**, or **Run with
UndefinedBehaviorSanitizer** to run the selected tests with that sanitizer.
Test Explorer shows the compiler's reason when it refuses a mode.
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

**Debug Blood Test** appears only with a compiler that supports
`blood test --emit-exe`. With a compatible compiler, select one native test,
set a source breakpoint, and enter a seed if prompted. Blood v0.0.30 does not
provide this option. Use the trace profiles to inspect VM test execution,
including seeded failures.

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

For toolchain, manifest, and source migration steps, see the
[Blood v0.0.30 upgrade notes](https://github.com/anomalyco/blood/releases/tag/v0.0.30#upgrading).
Blood v0.0.30 requires a checkout pin of at least 0.0.30 for automatic version
selection. Follow the upgrade notes to migrate an older pin before running
project tasks with the new compiler.

## Library source

Use **Go to Definition** on a qualified standard library symbol such as
`std.json.encode`. If the configured compiler can resolve it, VS Code opens
the declaration in a read-only editor.

Go to Definition also opens compiler-resolved source files from fetched
packages in a read-only editor. It uses the compiler's existing package cache.

## Package and workspace manifests

Use completion in `package.blood` or `workspace.blood` to see available
fields, and hover over a field name to read its description. With Blood
0.0.29 or later, `Ffi.links` entries can apply native build and link settings
to individual targets.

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

Open a runnable Blood package, set a breakpoint in a `.blood` file, and choose
**Debug Blood program** in Run and Debug. The extension builds the program
with `blood build --dev --symbols`.

- On **macOS**, use `lldb-dap` from PATH or Xcode. Set `blood.debug.adapterPath`
  to use a debugger from another location.
- On **Linux**, install and enable CodeLLDB, then set
  `"blood.debug.adapter": "codelldb"` to inspect Blood arguments and locals.
  Verified with Blood v0.0.27 and CodeLLDB 1.12.3 on x86-64 and ARM64.
  [VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=vadimcn.vscode-lldb) ·
  [Open VSX](https://open-vsx.org/extension/vadimcn/vscode-lldb)

## Tasks and snippets

Use **Tasks: Run Task** for Blood check, build, run, test, and lint tasks
discovered from workspace packages. **Blood: Run Project** saves open files
and starts the active project's entry point in a terminal.

Blood snippets are available from **Insert Snippet** or completion for
namespaces, functions, tests, types, services, and match expressions.
With **Editor: Format On Type** enabled for Blood, typing a closing brace
at the start of a line aligns it with its opening line.

## Contributing

Build and test instructions are in the
[repository README](https://github.com/LegacyCodeHQ/vscode-blood#development).
