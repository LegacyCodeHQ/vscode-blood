const assert = require('node:assert/strict');
const { execFileSync, spawnSync } = require('node:child_process');
const { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, unlinkSync, writeFileSync } = require('node:fs');
const { basename, dirname, join } = require('node:path');
const vscode = require('vscode');

async function until(find, message) {
  for (let attempt = 0; attempt < 80; attempt++) {
    const result = await find();
    if (result) return result;
    await new Promise(resolve => setTimeout(resolve, 200));
  }
  assert.fail(message);
}

async function replace(document, start, length, content) {
  const edit = new vscode.WorkspaceEdit();
  edit.replace(document.uri, new vscode.Range(document.positionAt(start), document.positionAt(start + length)), content);
  assert(await vscode.workspace.applyEdit(edit));
}

function at(document, text, offset = 0) {
  const start = document.getText().indexOf(text);
  assert(start >= 0, `missing fixture text: ${text}`);
  return document.positionAt(start + offset);
}

function landsOn(locations, document, text) {
  const position = at(document, text);
  return locations?.some(location => {
    const uri = location.targetUri || location.uri;
    const range = location.targetSelectionRange || location.range;
    return realpathSync(uri.fsPath) === realpathSync(document.uri.fsPath) && range.contains(position);
  });
}

async function checkContextualTypes(document) {
  const original = document.getText();
  const disk = readFileSync(document.uri.fsPath, 'utf8');
  const source = [
    '',
    'fn editor_identity<T>(move value: T) -> T { value }',
    'fn editor_inference() -> i32 {',
    '    let editor_config = editor_identity(move Config { value: 7 })',
    '    let editor_number = editor_identity(8i32)',
    '    editor_config.value + editor_number',
    '}',
    'enum EditorChoice { First, Second }',
    'fn editor_choose() -> EditorChoice { .First }',
    '',
  ].join('\n');
  await replace(document, original.length, 0, source);
  try {
    const range = new vscode.Range(at(document, 'let editor_config'), at(document, 'editor_config.value +'));
    await until(async () => {
      const hints = await vscode.commands.executeCommand('vscode.executeInlayHintProvider', document.uri, range);
      return hints?.some(hint => hint.label === ': compat.Config') && hints.some(hint => hint.label === ': i32');
    }, 'expected compiler-backed inlay hints for both generic bindings');

    const dot = at(document, '{ .First }', '{ .'.length);
    await replace(document, document.offsetAt(dot), 'First'.length, '');
    await until(async () => {
      const completions = await vscode.commands.executeCommand('vscode.executeCompletionItemProvider', document.uri, dot);
      const variants = completions?.items.filter(item => item.kind === vscode.CompletionItemKind.EnumMember);
      return variants?.some(item => item.label === 'First') && variants.some(item => item.label === 'Second');
    }, 'expected variants after a bare leading dot');
    assert.equal(readFileSync(document.uri.fsPath, 'utf8'), disk);
  } finally {
    await replace(document, original.length, document.getText().length - original.length, '');
  }
}

async function checkIndentation(root) {
  const uri = vscode.Uri.joinPath(root, 'indent-smoke.blood');
  writeFileSync(uri.fsPath, 'fn smoke() {');
  const document = await vscode.workspace.openTextDocument(uri);
  const editor = await vscode.window.showTextDocument(document);
  editor.options = { insertSpaces: true, tabSize: 4 };
  const end = document.lineAt(0).range.end;
  editor.selection = new vscode.Selection(end, end);
  await until(async () => {
    if (document.lineCount > 1) return true;
    await vscode.commands.executeCommand('workbench.action.focusActiveEditorGroup');
    await vscode.commands.executeCommand('type', { text: '\n' });
    return document.lineCount > 1;
  }, 'the focused test editor should receive the newline');
  assert.deepEqual(editor.selection.active, new vscode.Position(1, 4), 'opening brace should indent');
  await vscode.commands.executeCommand('type', { text: 'let n = 1u64' });
  await vscode.commands.executeCommand('type', { text: '\n' });
  await vscode.commands.executeCommand('type', { text: '}' });
  await until(() => document.lineAt(2).text === '}', 'typing a closing brace should align it with the opener');
}

async function checkLengthQuickFix(document) {
  const title = 'Replace .length with .len()';
  const original = document.getText();
  const saved = readFileSync(document.uri.fsPath, 'utf8');
  const extra = '\nstruct Sized { length: u64 }\n'
    + 'fn actual_length(record: Sized) -> u64 { record.length }\n'
    + 'fn length_probe(text: str) -> u64 { text.length }\n';
  await replace(document, original.length, 0, extra);
  const diagnostic = await until(() => vscode.languages.getDiagnostics(document.uri)
    .find(d => d.code === 'unknown_field' && d.message.includes('`length`')), 'expected a length diagnostic');
  const actionsAt = async (text) => {
    const start = at(document, text, text.indexOf('.') + 1);
    const actions = await vscode.commands.executeCommand('vscode.executeCodeActionProvider',
      document.uri, new vscode.Range(start, start), vscode.CodeActionKind.QuickFix.value);
    return actions.find(action => action.title === title);
  };
  assert.equal(await actionsAt('record.length'), undefined, 'a real length field should have no quick fix');
  const hasHint = diagnostic.message.includes('call `.len()` to get the length');
  const fix = await actionsAt('text.length');
  if (hasHint) {
    assert(fix?.edit, 'compiler hint should offer the .len() quick fix');
    assert(await vscode.workspace.applyEdit(fix.edit));
    assert(document.getText().includes('text.len()'));
    await until(() => !vscode.languages.getDiagnostics(document.uri).some(d => d.code === 'unknown_field'),
      'the quick fix should clear the compiler diagnostic');
  } else {
    assert.equal(fix, undefined, 'a compiler without the hint should offer no quick fix');
  }
  assert.equal(readFileSync(document.uri.fsPath, 'utf8'), saved, 'the quick fix should leave the file unsaved');
  await replace(document, original.length, document.getText().length - original.length, '');
  return hasHint;
}

async function checkMissingMatchArms(document) {
  const original = document.getText();
  const saved = readFileSync(document.uri.fsPath, 'utf8');
  const extra = '\nenum Choice { Yes, No, Pair(u64, u64) }\n'
    + 'fn choose(value: Choice) -> u64 {\n    match value {\n        .Yes => 1u64 // keep\n    }\n}\n';
  await replace(document, original.length, 0, extra);
  const diagnostic = await until(() => vscode.languages.getDiagnostics(document.uri)
    .find(d => d.code === 'non_exhaustive_match'), 'expected a missing match arm diagnostic');
  const actions = await vscode.commands.executeCommand('vscode.executeCodeActionProvider',
    document.uri, diagnostic.range, vscode.CodeActionKind.QuickFix.value);
  const fix = actions.find(action => action.title === 'Add missing match arms');
  assert(fix?.edit, 'compiler should offer to add the missing match arms');
  assert(await vscode.workspace.applyEdit(fix.edit));
  assert(document.getText().includes('.Yes => 1u64 // keep'));
  for (const hole of ['$handle_No', '$handle_Pair']) {
    await until(() => {
      const diagnostics = vscode.languages.getDiagnostics(document.uri);
      return diagnostics.every(d => d.code === 'typed_hole') && diagnostics.some(d => d.message.includes(hole));
    }, `the new arm should have a typed hole for ${hole}`);
    await replace(document, document.getText().indexOf(hole), hole.length, '2u64');
  }
  await until(() => !vscode.languages.getDiagnostics(document.uri).some(d => d.severity === vscode.DiagnosticSeverity.Error),
    'filling in the new arms should clear the compiler errors');
  assert.equal(readFileSync(document.uri.fsPath, 'utf8'), saved, 'the quick fix should leave the file unsaved');
  await replace(document, original.length, document.getText().length - original.length, '');
}

async function checkMissingFields(document) {
  const original = document.getText();
  const saved = readFileSync(document.uri.fsPath, 'utf8');
  const extra = '\nstruct Required { age: u64, size: u64, tall: bool }\n'
    + 'fn init_required() -> Required { .{ age: 1u64 } }\n';
  await replace(document, original.length, 0, extra);
  for (const field of ['size', 'tall']) {
    const diagnostic = await until(() => vscode.languages.getDiagnostics(document.uri)
      .find(d => d.code === 'missing_struct_field' &&
        (d.message.endsWith(`: ${field}`) || d.message.includes(`missing field \`${field}: `))),
      `expected a diagnostic for the required field ${field}`);
    const actions = await vscode.commands.executeCommand('vscode.executeCodeActionProvider',
      document.uri, diagnostic.range, vscode.CodeActionKind.QuickFix.value);
    const fix = actions.find(action => action.title === 'Add missing field');
    assert(fix?.edit, 'compiler should offer to add the required field');
    assert(await vscode.workspace.applyEdit(fix.edit));
    const hole = `$field_${field}`;
    assert(document.getText().includes(`${field}: ${hole}`));
  }
  for (const [hole, value] of [['$field_size', '2u64'], ['$field_tall', 'true']]) {
    await until(() => vscode.languages.getDiagnostics(document.uri)
      .some(d => d.code === 'typed_hole' && d.message.includes(hole)),
      `expected a typed hole for ${hole}`);
    await replace(document, document.getText().indexOf(hole), hole.length, value);
  }
  await until(() => !vscode.languages.getDiagnostics(document.uri).some(d => d.severity === vscode.DiagnosticSeverity.Error),
    'filling in both fields should clear the compiler errors');
  assert.equal(readFileSync(document.uri.fsPath, 'utf8'), saved, 'the quick fix should leave the file unsaved');
  await replace(document, original.length, document.getText().length - original.length, '');
}

async function checkEffectRows(document) {
  const original = document.getText();
  for (const [extra, code, row] of [
    ['\nstruct EffectError {}\nstruct OtherError {}\n'
      + 'fn raise_effect() fails { EffectError } { fail EffectError {} }\n'
      + 'fn effect_helper() fails { OtherError } { raise_effect()? }\n',
      'unhandled_failure', 'fails { compat.EffectError }'],
    ['\nservice EffectStore { fn read() -> u64 }\n'
      + 'fn effect_helper() -> u64 { EffectStore.read() }\n',
      'service_wiring', 'needs { compat.EffectStore }'],
  ]) {
    await replace(document, original.length, 0, extra);
    const diagnostic = await until(() => vscode.languages.getDiagnostics(document.uri)
      .find(d => d.code === code), `expected a diagnostic for ${row}`);
    const actions = await vscode.commands.executeCommand('vscode.executeCodeActionProvider',
      document.uri, diagnostic.range, vscode.CodeActionKind.QuickFix.value);
    const fix = actions.find(action => action.title === `Add ${row} to function`);
    assert(fix?.edit, `compiler should offer to add ${row}`);
    assert(await vscode.workspace.applyEdit(fix.edit));
    assert(document.getText().includes(row.startsWith('fails')
      ? 'fails { OtherError, compat.EffectError }' : row));
    await until(() => !vscode.languages.getDiagnostics(document.uri)
      .some(d => d.severity === vscode.DiagnosticSeverity.Error), `adding ${row} should clear the compiler error`);
    await replace(document, original.length, document.getText().length - original.length, '');
  }
}

async function checkEffectPropagation(root) {
  const files = ['effect-leaf.blood', 'effect-callers.blood', 'effect-boundary.blood'];
  for (const [code, row, sources, expected] of [
    ['service_wiring', 'needs { effects.Store }', [
      'service Store { fn read() -> u64 }\nlayer Live: Store { fn read() -> u64 { 42u64 } }\n'
        + 'fn leaf() -> u64 { Store.read() }\n',
      'fn middle() -> u64 { leaf() + leaf() }\nfn outer() -> u64 { middle() }\n',
      'fn handled() -> u64 { provide { Live } { outer() } }\n',
    ], ['leaf() -> u64 needs { effects.Store }', 'outer() -> u64 needs { effects.Store }']],
    ['unhandled_failure', 'fails { effects.IoError }', [
      'struct IoError {}\nstruct OtherError {}\n'
        + 'fn raise_error() -> u64 fails { IoError } { fail IoError {} }\n'
        + 'fn leaf() -> u64 { raise_error()? }\n',
      'fn middle() -> u64 fails { OtherError } { let label = "é😀"; leaf() }\n'
        + 'fn outer() -> u64 fails { OtherError } { middle()? }\n',
      'fn handled() -> u64 { try { outer()? } catch { _ => 0u64 } }\n',
    ], ['leaf() -> u64 fails { effects.IoError }', 'outer() -> u64 fails { OtherError, effects.IoError }']],
  ]) {
    const [leaf, callers, boundary] = await Promise.all(files.map(async (file, index) => {
      const uri = vscode.Uri.joinPath(root, file);
      const source = 'namespace effects;\n' + sources[index];
      if (code === 'service_wiring') {
        writeFileSync(uri.fsPath, source);
        return vscode.workspace.openTextDocument(uri);
      }
      const document = await vscode.workspace.openTextDocument(uri);
      await replace(document, 0, document.getText().length, source);
      return document;
    }));
    await vscode.window.showTextDocument(leaf);
    const availableActions = async () => {
      const diagnostic = vscode.languages.getDiagnostics(leaf.uri).find(d => d.code === code);
      if (!diagnostic) return;
      try {
        return await vscode.commands.executeCommand('vscode.executeCodeActionProvider',
          leaf.uri, diagnostic.range, vscode.CodeActionKind.QuickFix.value);
      } catch (error) {
        if (error.name !== 'Canceled') throw error;
      }
    };
    const title = `Propagate ${row} to callers`;
    if (code === 'service_wiring') {
      const unrelated = 'fn unrelated() -> u64 { Store.read() }\n';
      const end = boundary.getText().length;
      await replace(boundary, end, 0, unrelated);
      const actions = await until(async () => {
        const actions = await availableActions();
        return actions?.some(action => action.title === `Add ${row} to function`) && actions;
      }, 'expected the local fix while the workspace cannot validate');
      assert(!actions.some(action => action.title === title), 'the workspace fix must not edit an unrelated diagnostic');
      await replace(boundary, end, unrelated.length, '');
    }
    const fix = await until(async () => {
      const actions = await availableActions();
      return actions?.find(action => action.title === title && action.edit);
    }, `expected a validated workspace fix for ${row}`);
    assert.deepEqual(fix.edit.entries().map(([uri]) => uri.fsPath).sort(), [leaf.uri.fsPath, callers.uri.fsPath].sort());
    // Apply the inspected edits directly in the smoke test. The normal quick fix opens a preview.
    const reviewed = new vscode.WorkspaceEdit();
    for (const [uri, edits] of fix.edit.entries()) reviewed.set(uri, edits);
    assert(await vscode.workspace.applyEdit(reviewed));
    assert(leaf.getText().includes(expected[0]));
    assert(callers.getText().includes(expected[1]));
    if (code === 'unhandled_failure') assert(callers.getText().includes('leaf()?'));
    assert.equal(boundary.getText(), 'namespace effects;\n' + sources[2]);
  }
}

async function checkStandardLibraryDefinition(document) {
  const original = document.getText();
  await replace(document, original.length, 0, '\nfn show_json() -> str { std.json.encode(5u64) }\n');
  const definition = await until(async () => {
    const targets = await vscode.commands.executeCommand('vscode.executeDefinitionProvider',
      document.uri, at(document, 'std.json.encode', 'std.json.'.length));
    return targets?.find(target => target.uri?.scheme === 'blood-stdlib');
  }, 'Go to Definition should resolve the standard library declaration');
  const source = await vscode.workspace.openTextDocument(definition.uri);
  assert.equal(source.languageId, 'blood');
  const start = definition.range.start;
  const declaration = source.lineAt(start.line).text;
  assert.match(declaration.slice(start.character), /^encode\b/, `unexpected declaration: ${declaration}`);
  assert(!source.isDirty, 'opening the compiler declaration should leave the read-only document clean');
  await replace(document, original.length, document.getText().length - original.length, '');
}

async function checkPackageDefinition(document) {
  const original = document.getText();
  await replace(document, original.length, 0, '\nfn use_dependency() -> u64 { fixturedep.fixture_value() }\n');
  const definition = await until(async () => {
    const targets = await vscode.commands.executeCommand('vscode.executeDefinitionProvider',
      document.uri, at(document, 'fixturedep.fixture_value', 'fixturedep.'.length));
    return targets?.find(target => target.uri?.scheme === 'blood-package');
  }, 'Go to Definition should open the fetched package source read-only');
  const source = await vscode.workspace.openTextDocument(definition.uri);
  assert.equal(source.languageId, 'blood');
  assert.equal(source.getText(definition.range), 'fixture_value');
  await replace(document, original.length, document.getText().length - original.length, '');
}

async function checkManifestEditing(root) {
  const manifest = await vscode.workspace.openTextDocument(vscode.Uri.joinPath(root, 'package.blood'));
  const position = at(manifest, 'version:', 2);
  const hovers = await vscode.commands.executeCommand('vscode.executeHoverProvider', manifest.uri, position);
  assert(hovers.some(hover => hover.contents.some(content => content.value.includes('SemVer format'))));
  const original = manifest.getText();
  const close = original.lastIndexOf('}');
  await replace(manifest, close, 0, '    \n');
  const completions = await vscode.commands.executeCommand('vscode.executeCompletionItemProvider',
    manifest.uri, manifest.positionAt(close + 4));
  const fields = completions.items.filter(item => item.kind === vscode.CompletionItemKind.Field);
  assert(fields.some(item => item.label === 'test_deps' && item.insertText === 'test_deps: '));
  assert(!fields.some(item => item.label === 'version'), 'existing manifest keys should be omitted');
  await replace(manifest, close, '    \n'.length, '');

  const nested = '    ffi: Ffi { ar, links: [Link { ta }] },\n    grants: [Grant { so }],\n';
  await replace(manifest, close, 0, nested);
  for (const [prefix, key] of [['ar,', 'archives'], ['ta }', 'target'], ['so }', 'source']]) {
    const items = await vscode.commands.executeCommand('vscode.executeCompletionItemProvider',
      manifest.uri, manifest.positionAt(close + nested.indexOf(prefix) + 2));
    assert(items.items.some(item => item.label === key && item.insertText === `${key}: `),
      `expected manifest completion for ${key}`);
  }
  await replace(manifest, close, nested.length, '');
}

async function checkDependencyTasks(root) {
  const offered = await vscode.tasks.fetchTasks({ type: 'blood' });
  for (const [action, command] of [['pkg-fetch', 'fetch'], ['pkg-lock', 'lock']]) {
    const task = offered.find(candidate => candidate.definition.action === action && candidate.definition.project === '.');
    assert(task, `expected a Blood task for pkg ${command}`);
    assert.deepEqual(task.execution.args, ['pkg', command]);
    assert.equal(task.execution.options.cwd, root.fsPath);
  }
}

async function checkDependencyQuickFixes(root) {
  const manifest = await vscode.workspace.openTextDocument(vscode.Uri.joinPath(root, 'package.blood'));
  if (manifest.isDirty) await manifest.save();
  await vscode.window.showTextDocument(manifest);
  const lock = vscode.Uri.joinPath(root, 'package.lock').fsPath;
  const originalLock = readFileSync(lock, 'utf8');
  const config = vscode.workspace.getConfiguration('blood', root);
  const compilerSetting = config.inspect('compiler.path').workspaceValue;
  async function find(title, document = manifest) {
    const position = new vscode.Position(0, 0);
    const actions = await vscode.commands.executeCommand('vscode.executeCodeActionProvider',
      document.uri, new vscode.Range(position, position), vscode.CodeActionKind.QuickFix.value);
    const fix = actions.find(action => action.title === title);
    assert.equal(fix?.command?.command, 'blood.repairDependencies', `expected the ${title} command`);
    assert.equal(fix.edit, undefined);
    return fix.command;
  }
  async function run(command, action, expectedArgs) {
    let completed;
    const listener = vscode.tasks.onDidEndTaskProcess(event => {
      if (event.execution.task.definition.action === action) completed = event;
    });
    try {
      await vscode.commands.executeCommand(command.command, ...command.arguments);
      const end = await until(() => completed, `the ${action} task did not finish`);
      assert.equal(end.exitCode, 0);
      assert.equal(end.execution.task.execution.options.cwd, root.fsPath);
      assert.deepEqual(end.execution.task.execution.args, expectedArgs);
    } finally {
      listener.dispose();
    }
  }

  try {
    unlinkSync(lock);
    const missing = await find('Refresh dependency lock');
    assert(!existsSync(lock), 'opening Quick Fix must not create a lock');
    await run(missing, 'pkg-lock', ['pkg', 'lock']);
    assert.equal(readFileSync(lock, 'utf8'), originalLock);

    const stale = originalLock.replace(/(commit: ")[a-f\d]+"/, '$1' + 'a'.repeat(40) + '"');
    assert.notEqual(stale, originalLock, 'the fixture lock should contain a commit pin');
    writeFileSync(lock, stale);
    const lockDocument = await vscode.workspace.openTextDocument(vscode.Uri.file(lock));
    const outdated = await find('Refresh dependency lock', lockDocument);
    assert.equal(readFileSync(lock, 'utf8'), stale, 'opening Quick Fix must not overwrite a lock');
    await run(outdated, 'pkg-lock', ['pkg', 'lock']);
    assert.equal(readFileSync(lock, 'utf8'), originalLock);

    // Give only the quick fix and its task a cold cache. The editor compiler
    // continues using its own warm cache, so it cannot mask the refusal.
    const wrapper = join(dirname(root.fsPath), `dependency-compiler-${basename(root.fsPath)}.sh`);
    writeFileSync(wrapper, [
      '#!/bin/sh',
      'export BLOOD_PKG_CACHE="$0.cache"',
      'export BLOOD_CACHE_DIR="$0.build"',
      'exec "$BLOOD_COMPILER" "$@"',
      '',
    ].join('\n'), { mode: 0o700 });
    await config.update('compiler.path', wrapper, vscode.ConfigurationTarget.Workspace);
    const cold = spawnSync(wrapper, ['--frozen', 'check', '--json'], { cwd: root.fsPath, encoding: 'utf8' });
    assert.match(cold.stdout, /run blood pkg fetch/, cold.stderr || cold.stdout || 'expected a cold-cache diagnostic');
    const fetch = await find('Fetch dependencies');
    assert(!existsSync(wrapper + '.cache'), 'opening Quick Fix must not populate the dependency cache');
    await run(fetch, 'pkg-fetch', ['pkg', 'fetch']);
    assert(existsSync(wrapper + '.cache'));
    assert.equal(readFileSync(lock, 'utf8'), originalLock);
  } finally {
    await config.update('compiler.path', compilerSetting, vscode.ConfigurationTarget.Workspace);
    if (!existsSync(lock) || readFileSync(lock, 'utf8') !== originalLock) {
      writeFileSync(lock, originalLock);
    }
  }
}

async function checkReachingTests(root) {
  const uri = vscode.Uri.joinPath(root, 'reachability.blood');
  writeFileSync(uri.fsPath, 'namespace compat;\n');
  const document = await vscode.workspace.openTextDocument(uri);
  await replace(document, document.getText().length, 0, [
    'fn reaching_leaf() -> u64 {',
    '    12u64',
    '}',
    'fn reaching_caller() -> u64 { reaching_leaf() }',
    'test "reaches through a caller" { assert reaching_caller() == 12u64 }',
    'test "unrelated deliberately fails" { assert false }',
    '',
  ].join('\n'));
  const editor = await vscode.window.showTextDocument(document);
  const cursor = at(document, '12u64', 1);
  editor.selection = new vscode.Selection(cursor, cursor);
  await vscode.commands.executeCommand('blood.runTestsThatReach');
  const result = JSON.parse(execFileSync(process.env.BLOOD_COMPILER, ['test', '--last', '--json'],
    { cwd: root.fsPath, encoding: 'utf8' }));
  assert.equal(result.filter, 'compat.reaches through a caller');
  assert.equal(result.picked, 1);
  assert.equal(result.passed, 1);
}

async function checkContinuousRun(root) {
  const leaf = vscode.Uri.joinPath(root, 'watch-leaf.blood');
  const source = readFileSync(leaf.fsPath, 'utf8');
  const wrapper = vscode.Uri.joinPath(root, 'watch-compiler.sh').fsPath;
  writeFileSync(wrapper, [
    '#!/bin/sh',
    '"$BLOOD_COMPILER" "$@"',
    'status=$?',
    'if [ "$1" = test ]; then printf "%s\\n" "$*" >> "$0.log"; fi',
    'exit "$status"',
    '',
  ].join('\n'), { mode: 0o700 });
  const log = () => existsSync(wrapper + '.log') ? readFileSync(wrapper + '.log', 'utf8').split('\n').filter(Boolean) : [];
  const runs = () => log().filter(line => line.includes(' --exact '));
  const fileListings = () => log().filter(line => line.includes('--all-reaching ./watch-leaf.blood'));
  const configuration = vscode.workspace.getConfiguration('blood', root);
  const previous = configuration.inspect('compiler.path').workspaceValue;
  await configuration.update('compiler.path', wrapper, vscode.ConfigurationTarget.Workspace);
  const document = await vscode.workspace.openTextDocument(leaf);
  const save = async text => {
    await replace(document, 0, document.getText().length, text);
    assert(await document.save());
  };
  try {
    await vscode.commands.executeCommand('testing.startContinuousRun');
    await until(() => runs().some(line => line.includes('compat.watch indirect') && line.includes('compat.watch unrelated')),
      'Continuous Run did not run the selected tests initially');
    // Let the initial run and any queued startup notifications finish before the first save.
    await new Promise(resolve => setTimeout(resolve, 650));

    const beforeValue = runs().length;
    const changed = source.replace('12u64', '13u64');
    await save(changed);
    const indirect = await until(() => runs()[beforeValue], 'the indirect test did not rerun after saving its dependency');
    assert(indirect.includes('compat.watch indirect'), log().join('\n'));
    assert(!indirect.includes('compat.watch unrelated'), log().join('\n'));

    const beforeComment = runs().length;
    const listings = fileListings().length;
    await save(changed + '// comment-only edit\n');
    await until(() => fileListings().length > listings, 'Continuous Run did not inspect the comment-only save');
    await new Promise(resolve => setTimeout(resolve, 850));
    assert.equal(runs().length, beforeComment, 'a comment-only save should not start a test run');

    await save('namespace compat;\nfn }\n');
    const fallback = await until(() => runs()[beforeComment], 'a syntax error should attempt all selected project tests');
    assert(fallback.includes('compat.watch indirect'));
    assert(fallback.includes('compat.watch unrelated'));
  } finally {
    await vscode.commands.executeCommand('testing.stopContinuousRun');
    if (document.getText() !== source) await save(source);
    await configuration.update('compiler.path', previous, vscode.ConfigurationTarget.Workspace);
  }
}

async function checkScopedTests(root) {
  const version = execFileSync(process.env.BLOOD_COMPILER, ['--version'], { encoding: 'utf8' });
  const [, major, minor, patch] = /^blood (\d+)\.(\d+)\.(\d+)/m.exec(version);
  if (+major === 0 && +minor === 0 && +patch < 29) return false;

  const fixture = mkdtempSync(join(dirname(root.fsPath), 'scoped-tests-'));
  const destination = join(root.fsPath, 'scoped-tests');
  const files = {
    'workspace.blood': 'Workspace { members: ["app", "peer", "shared", "unrelated"], default: ["app"] }\n',
    'app/package.blood': 'Package { name: "app", entry: "app.main", deps: [Dep { name: "shared", source: .Workspace }] }\n',
    'app/main.blood': 'namespace app; fn main() {}\n',
    'app/app_tests.blood': 'namespace app;\ntest "isolated access" { assert shared.value() == 42u64 }\ntest "sibling case" { assert false }\n',
    'peer/package.blood': 'Package { name: "peer" }\n',
    'peer/peer_tests.blood': 'namespace peer;\ntest "independent check" { assert true }\n',
    'shared/package.blood': 'Package { name: "shared" }\n',
    'shared/lib.blood': 'namespace shared; pub fn value() -> u64 { 42u64 }\n',
    'unrelated/package.blood': 'Package { name: "unrelated" }\n',
    'unrelated/main.blood': 'namespace unrelated; fn broken() { does_not_exist() }\n',
  };
  for (const [name, source] of Object.entries(files)) {
    const path = join(fixture, name);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, source);
  }

  const wrapper = join(root.fsPath, 'scoped-compiler.sh');
  writeFileSync(wrapper, [
    '#!/bin/sh',
    'if [ "$1" = test ] && [ "$PWD" = "${0%/*}/scoped-tests" ]; then',
    '  case " $* " in',
    '    *" --list "*" ./app/ "*) printf "%s\\n" "$*" > "$0.list" ;;',
    '    *" --exact "*)',
    '      result=$("$BLOOD_COMPILER" "$@")',
    '      status=$?',
    '      printf "%s\\n" "$result" > "$0.result"',
    '      printf "%s\\n" "$result"',
    '      exit "$status" ;;',
    '  esac',
    'fi',
    'exec "$BLOOD_COMPILER" "$@"',
    '',
  ].join('\n'), { mode: 0o700 });
  const configuration = vscode.workspace.getConfiguration('blood', root);
  const previous = configuration.inspect('compiler.path').workspaceValue;
  await configuration.update('compiler.path', wrapper, vscode.ConfigurationTarget.Workspace);
  try {
    // Expose the fixture only after the broken package is in place.
    renameSync(fixture, destination);
    await until(async () => {
      await vscode.commands.executeCommand('testing.refreshTests');
      return existsSync(wrapper + '.list');
    }, 'Test Explorer did not fall back to package discovery');
    const testId = (file, name) => until(async () => {
      const ids = await vscode.commands.executeCommand('vscode.testing.getTestsInFile',
        vscode.Uri.file(join(destination, file)));
      return ids.find(parts => parts.at(-1).endsWith(JSON.stringify(name) + ']'))?.join('\0');
    }, `Test Explorer did not discover ${name}`);
    const app = await testId('app/app_tests.blood', 'app.isolated access');
    const peer = await testId('peer/peer_tests.blood', 'peer.independent check');
    const resultFile = wrapper + '.result';
    const run = async (command, ...args) => {
      if (existsSync(resultFile)) unlinkSync(resultFile);
      await vscode.commands.executeCommand(command, ...args);
      return until(() => {
        const output = existsSync(resultFile) && readFileSync(resultFile, 'utf8').trim();
        return output && JSON.parse(output);
      }, `Test Explorer did not run tests for ${command}`);
    };
    const document = await vscode.workspace.openTextDocument(join(destination, 'app/app_tests.blood'));
    const editor = await vscode.window.showTextDocument(document);
    const cursor = at(document, 'test "isolated access"');
    editor.selection = new vscode.Selection(cursor, cursor);
    const report = await run('testing.runAtCursor');
    assert.equal(report.picked, 1, JSON.stringify(report));
    assert.equal(report.passed, 1, JSON.stringify(report));
    assert.equal(report.choices[0].name, 'app.isolated access');

    // VS Code's run profile group is 2. Run both discovered test IDs in the same request.
    const pair = await run('vscode.runTestsById', 2, app, peer);
    assert.equal(pair.picked, 2, JSON.stringify(pair));
    assert.equal(pair.passed, 2, JSON.stringify(pair));
    assert.deepEqual(pair.choices.map(choice => choice.name).sort(), ['app.isolated access', 'peer.independent check']);

    writeFileSync(join(destination, 'shared/lib.blood'),
      'namespace shared; pub fn value() -> u64 { missing_dependency_value() }\n');
    const blocked = await run('vscode.runTestsById', 2, app);
    assert.equal(blocked.ok, false, JSON.stringify(blocked));
    assert.equal(blocked.picked, 0, JSON.stringify(blocked));
    assert.match(blocked.refusals[0].why, /missing_dependency_value.*shared\/lib\.blood/);
    await until(() => vscode.commands.executeCommand('vscode.peekTestError', app),
      'Test Explorer did not attach an error to the selected test');
    await until(async () => {
      await vscode.commands.executeCommand('testing.openMessageInEditor');
      return vscode.workspace.textDocuments.some(item => item.uri.scheme === 'vscode-test-data'
        && item.uri.query === app && item.getText().includes('missing_dependency_value'));
    }, 'Test Explorer did not display the dependency diagnostic on the selected test');
    return true;
  } finally {
    await configuration.update('compiler.path', previous, vscode.ConfigurationTarget.Workspace);
  }
}

exports.run = async function () {
  const compilerOnly = vscode.workspace.getConfiguration('blood').get('server.backend') === 'compiler';
  const root = vscode.workspace.workspaceFolders[0].uri;
  const main = await vscode.workspace.openTextDocument(vscode.Uri.joinPath(root, 'main.blood'));
  const answer = await vscode.workspace.openTextDocument(vscode.Uri.joinPath(root, 'answer.blood'));
  await vscode.window.showTextDocument(main);
  await vscode.extensions.getExtension('legacycodehq.blood').activate();
  await checkContinuousRun(root);
  await vscode.window.showTextDocument(main);
  assert.equal(main.languageId, 'blood');
  const use = main.getText().indexOf('answer()');
  const pos = main.positionAt(use + 2);
  await until(async () => {
    const definitions = await vscode.commands.executeCommand('vscode.executeDefinitionProvider', main.uri, pos);
    return landsOn(definitions, answer, 'answer()');
  }, 'cross-file definition did not resolve');
  const hover = await vscode.commands.executeCommand('vscode.executeHoverProvider', main.uri, pos);
  assert(hover.some(item => item.contents.some(content => (content.value || content).includes('answer'))));
  const literal = answer.getText().indexOf('42');
  await replace(answer, literal, 2, '"wrong"');
  await until(() => vscode.languages.getDiagnostics(answer.uri).find(d => d.severity === vscode.DiagnosticSeverity.Error),
    'compiler type error did not reach VS Code');
  await replace(answer, literal, 7, '42');
  await until(() => !vscode.languages.getDiagnostics(answer.uri).some(d => d.severity === vscode.DiagnosticSeverity.Error),
    'compiler diagnostic did not clear');
  let verified = 'selective continuous runs and syntax-error fallback, plus cross-file definition, hover, and live compiler diagnostics';
  if (await checkLengthQuickFix(main)) verified += ', plus the .length quick fix';
  await checkMissingMatchArms(main);
  await checkMissingFields(main);
  verified += ', plus quick fixes for missing match arms and required fields';
  await checkStandardLibraryDefinition(main);
  await checkPackageDefinition(main);
  verified += ', plus read-only standard library and fetched package definitions';
  await checkManifestEditing(root);
  verified += ', plus package manifest completion and hover';
  await checkDependencyTasks(root);
  verified += ', plus dependency repair tasks';
  if (!compilerOnly) {
    await checkEffectRows(main);
    verified += ', plus needs and fails quick fixes';
    const hints = await vscode.commands.executeCommand('vscode.executeInlayHintProvider', main.uri,
      new vscode.Range(new vscode.Position(0, 0), main.lineAt(main.lineCount - 1).range.end));
    assert(hints?.some(hint => hint.label === ': Config'), 'inferred Config hint missing');
    await checkContextualTypes(main);
    const signature = await vscode.commands.executeCommand('vscode.executeSignatureHelpProvider',
      main.uri, at(main, 'make_config()', 'make_config('.length));
    assert(signature?.signatures.some(item => item.label.includes('make_config()')), 'signature help missing');
    const type = await vscode.commands.executeCommand('vscode.executeTypeDefinitionProvider',
      main.uri, at(main, 'config.value', 2));
    assert(landsOn(type, answer, 'Config {'), 'Config type definition missing');
    const implementations = await vscode.commands.executeCommand('vscode.executeImplementationProvider',
      answer.uri, at(answer, 'Describe {', 2));
    assert(landsOn(implementations, answer, 'Config {\n    fn describe'), 'Describe implementation missing');

    const methods = await vscode.commands.executeCommand('vscode.executeCompletionItemProvider',
      answer.uri, at(answer, 'config.describe()', 'config.'.length));
    const describe = methods.items.find(item => (item.label.label || item.label) === 'describe');
    assert.equal(describe?.detail, 'describe() -> str');
    assert.equal(describe?.label.detail, '() -> str');
    assert.equal(describe?.label.description, 'compat.Describe');
    assert.equal(describe?.documentation, 'Returns a description of the value.');

    for (const [document, position, name, expected] of [
      [main, at(main, 'config.value', 'config.'.length), 'amount', 'amount: value'],
      [answer, at(answer, 'wrap_config(value', 'wrap_config('.length), 'input', 'value: input'],
    ]) {
      const edit = await vscode.commands.executeCommand('vscode.executeDocumentRenameProvider',
        document.uri, position, name);
      assert(edit?.entries().some(([uri, edits]) =>
        realpathSync(uri.fsPath) === realpathSync(answer.uri.fsPath)
          && edits.some(change => change.newText === expected)), `rename did not produce ${expected}`);
    }

    const references = await vscode.commands.executeCommand('vscode.executeReferenceProvider', main.uri, pos);
    assert(references.some(reference => reference.uri.fsPath === answer.uri.fsPath));
    const before = await vscode.commands.executeCommand('vscode.provideDocumentSemanticTokens', main.uri);
    assert(before.data.length > 0);
    await replace(main, use + 3, 'wer()'.length, '');
    const edited = main.positionAt(use + 3);
    const completion = await vscode.commands.executeCommand('vscode.executeCompletionItemProvider', main.uri, edited);
    assert(completion.items.some(item => (item.label.label || item.label) === 'answer'));
    const after = await vscode.commands.executeCommand('vscode.provideDocumentSemanticTokens', main.uri);
    assert(after.data.length > 0);
    await replace(main, use + 3, 0, 'wer()');
    verified += ', plus references, trait and leading-dot completion, semantic tokens, compiler-backed inlay hints, signature help, type definitions, implementations, and shorthand rename';
  }
  await checkIndentation(root);
  verified += ', plus automatic closing-brace indentation';
  if (!compilerOnly) {
    await checkEffectPropagation(root);
    verified += ', plus validated effect propagation through callers';
  }
  await checkReachingTests(root);
  verified += ', plus running only tests that reach the cursor definition';
  await checkDependencyQuickFixes(root);
  verified += ', plus dependency repair quick fixes';
  if (!compilerOnly && await checkScopedTests(root)) verified += ', plus Test Explorer isolation for single and multi-package selections and dependency error reporting';
  const backend = compilerOnly ? 'compiler' : 'standalone + compiler';
  writeFileSync(process.env.BLOOD_COMPAT_EDITOR_RESULT,
    `VS Code ${vscode.version}: ${backend} passed ${verified}.\n`);
};
