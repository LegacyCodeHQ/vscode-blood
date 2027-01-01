# Blood extension demo

Browse the [individual feature screenshots](screenshots/README.md).

Use Blood v0.0.30 and a local extension build to try the demo. From the
repository root, build the server and package the extension.

```sh
cargo build --locked -p blood-language-server
bun run --cwd extensions/vscode package
```

Install the resulting VSIX in a clean VS Code or VSCodium profile. In that
profile, set `blood.server.path` to the absolute path to
`target/debug/blood-language-server`, and point `blood.compiler.path` to
your Blood compiler if it is outside PATH. Restart the extension host.
Open a copy of this folder as its own workspace so the demo edits
stay separate from the checked-in example.

## Suggested shots

1. Start in `invoice.blood`. On the last line of `total`, replace
   `invoice.subtotal` with `invoice.`. Show the member completions and
   choose `subtotal`.
2. Open `main.blood` and go to the definition of `total`. Show the jump
   to `invoice.blood`.
3. In `main.blood`, change `subtotal: 300` to `subtotal: "300"`. Pause
   on the compiler error, then restore `300` and show it clear.
4. In Testing, run **adds tax to the subtotal** and show the green result.
5. Put the cursor inside `total` and run **Blood: Run Tests That Reach This**
   to run the invoice test from the editor.

For a longer demo, add any of these shots:

- Rename `total` to `invoice_total` with F2 and show the change in both files.
- Add `.clone()` after `invoice.subtotal`, run **Blood: Lint Current File**,
  then apply **Remove unnecessary clone** from the Quick Fix menu.
- Put a gutter breakpoint on `let tax` in `invoice.blood`. Start **Debug Blood
  program**, show the Variables pane and call stack, then step once. On Linux,
  install CodeLLDB and set `"blood.debug.adapter": "codelldb"` to inspect locals.

Keep the relevant editor pane visible and close auxiliary views before capturing each shot.
