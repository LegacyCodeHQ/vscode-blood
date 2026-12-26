const assert = require('node:assert/strict');
const { writeFileSync } = require('node:fs');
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

exports.run = async function () {
  const compilerOnly = vscode.workspace.getConfiguration('blood').get('server.backend') === 'compiler';
  const root = vscode.workspace.workspaceFolders[0].uri;
  const main = await vscode.workspace.openTextDocument(vscode.Uri.joinPath(root, 'main.blood'));
  const answer = await vscode.workspace.openTextDocument(vscode.Uri.joinPath(root, 'answer.blood'));
  await vscode.window.showTextDocument(main);
  await vscode.extensions.getExtension('legacycodehq.blood').activate();
  assert.equal(main.languageId, 'blood');
  const use = main.getText().indexOf('answer()');
  const pos = main.positionAt(use + 2);
  await until(async () => {
    const definitions = await vscode.commands.executeCommand('vscode.executeDefinitionProvider', main.uri, pos);
    return definitions.some(definition => (definition.uri || definition.targetUri).fsPath === answer.uri.fsPath);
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
  let verified = 'cross-file definition, hover, and live compiler diagnostics';
  if (!compilerOnly) {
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
    verified += ', plus editor references, completion, and semantic tokens';
  }
  const backend = compilerOnly ? 'compiler' : 'standalone + compiler';
  writeFileSync(process.env.BLOOD_COMPAT_EDITOR_RESULT,
    `VS Code ${vscode.version}: ${backend} passed ${verified}.\n`);
};
