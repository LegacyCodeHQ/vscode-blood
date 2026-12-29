import { relative } from "node:path";
import {
  CodeAction, CodeActionKind, Diagnostic, DiagnosticSeverity, Disposable, EndOfLine, Range,
  TextDocument, WorkspaceEdit, commands, languages, window, workspace,
} from "vscode";
import type { PublishDiagnosticsParams } from "vscode-languageclient/node";
import { lengthFixOffset } from "./lengthFix";
import { matchFix } from "./matchFix";
import { fieldFix } from "./fieldFix";
import { bloodExecutable, bloodProject, runBlood } from "./toolchain";

interface Finding {
  rule: string;
  severity: string;
  message: string;
  fixable?: boolean;
  span?: { file: string; byte_lo: number; byte_hi: number; snippet: string } | null;
}

const SOURCE = "Blood lint";

function replacement(title: string, document: TextDocument, diagnostic: Diagnostic, range: Range, text: string): CodeAction {
  const action = new CodeAction(title, CodeActionKind.QuickFix);
  action.diagnostics = [diagnostic];
  action.edit = new WorkspaceEdit();
  action.edit.replace(document.uri, range, text);
  return action;
}

export function registerLint(compilerFixDiagnostics: Map<string, PublishDiagnosticsParams>): Disposable {
  const diagnostics = languages.createDiagnosticCollection("blood-lint");
  const fixable = new WeakMap<Diagnostic, { version: number; source: string }>();
  const pending = new Map<string, AbortController>();

  async function lint(document: TextDocument, reportErrors: boolean): Promise<void> {
    if (!workspace.isTrusted || document.languageId !== "blood" || document.uri.scheme !== "file") return;
    const key = document.uri.toString();
    pending.get(key)?.abort();
    const abort = new AbortController();
    pending.set(key, abort);
    diagnostics.delete(document.uri);
    try {
      if (document.isDirty && (!reportErrors || !await document.save())) return;
      const root = await bloodProject(document.uri);
      const compiler = bloodExecutable(document.uri);
      if (!root || !compiler) throw new Error("Open a Blood project and configure the Blood compiler.");
      const version = document.version;
      const path = relative(root.fsPath, document.uri.fsPath).replaceAll("\\", "/");
      const result = JSON.parse(await runBlood(compiler, ["lint", "--json", "./" + path], root.fsPath, abort.signal));
      if (!Array.isArray(result.findings)) throw new Error(result.message || "Blood did not return lint findings.");
      if (abort.signal.aborted || document.isClosed || document.version !== version) return;
      const bytes = Buffer.from(document.getText());
      const findings: Diagnostic[] = [];
      for (const finding of result.findings as Finding[]) {
        const span = finding.span;
        if (!span || span.file.replaceAll("\\", "/").replace(/^\.\//, "") !== path ||
          !Number.isSafeInteger(span.byte_lo) || !Number.isSafeInteger(span.byte_hi) ||
          span.byte_lo < 0 || span.byte_hi < span.byte_lo || span.byte_hi > bytes.length) continue;
        const source = bytes.subarray(span.byte_lo, span.byte_hi).toString();
        if (!source || source !== span.snippet) continue;
        const start = bytes.subarray(0, span.byte_lo).toString().length;
        const range = new Range(document.positionAt(start), document.positionAt(start + source.length));
        const diagnostic = new Diagnostic(range, finding.message,
          finding.severity === "warning" ? DiagnosticSeverity.Warning : DiagnosticSeverity.Information);
        diagnostic.source = SOURCE;
        diagnostic.code = finding.rule;
        if (finding.fixable) fixable.set(diagnostic, { version, source });
        findings.push(diagnostic);
      }
      diagnostics.set(document.uri, findings);
      if (reportErrors && !findings.length) void window.showInformationMessage("Blood lint found no source-level issues in this file.");
    } catch (error) {
      if (!abort.signal.aborted && reportErrors) void window.showErrorMessage(`Blood lint: ${String(error)}`);
    } finally {
      if (pending.get(key) === abort) pending.delete(key);
    }
  }

  const actions = languages.registerCodeActionsProvider({ language: "blood", scheme: "file" }, {
    provideCodeActions(document, range, context) {
      const result: CodeAction[] = [];
      const compilerBatch = compilerFixDiagnostics.get(document.uri.toString());
      // VS Code may reconstruct the incoming diagnostics, so use the collection's own objects.
      for (const diagnostic of diagnostics.get(document.uri) ?? []) {
        const fix = fixable.get(diagnostic);
        if (!fix || fix.version !== document.version || !diagnostic.range.intersection(range) ||
          document.getText(diagnostic.range) !== fix.source) continue;
        if ((diagnostic.code === "redundant_self_copy" || diagnostic.code === "needless_clone") &&
          /^\w+(?:\.\w+)*\.clone\(\)$/.test(fix.source)) {
          result.push(replacement("Remove unnecessary clone", document, diagnostic, diagnostic.range,
            fix.source.slice(0, -".clone()".length)));
        }
      }
      for (const diagnostic of context.diagnostics) {
        const span = diagnostic.range;
        if (compilerBatch?.version === document.version && span.intersection(range) &&
          compilerBatch.diagnostics.some(reported => reported.message === diagnostic.message &&
            span.isEqual(new Range(reported.range.start.line, reported.range.start.character,
              reported.range.end.line, reported.range.end.character)))) {
          const source = document.getText(span);
          const offset = span.isSingleLine ? lengthFixOffset(diagnostic, source,
            document.lineAt(span.end.line).text.slice(span.end.character), document.version, compilerBatch.version) : undefined;
          if (offset !== undefined) {
            const start = document.positionAt(document.offsetAt(span.start) + offset);
            result.push(replacement("Replace .length with .len()", document, diagnostic, new Range(start, span.end), "len()"));
          }
          const missingArms = diagnostic.code === "non_exhaustive_match";
          if (missingArms || diagnostic.code === "missing_struct_field") {
            const options = window.visibleTextEditors.find(editor => editor.document === document)?.options;
            const indent = options?.insertSpaces === false ? "\t" :
              " ".repeat(typeof options?.tabSize === "number" ? options.tabSize : 4);
            const line = document.lineAt(span.start.line);
            const fix = (missingArms ? matchFix : fieldFix)(diagnostic, source, document.getText(),
              line.text.slice(0, line.firstNonWhitespaceCharacterIndex), indent, document.eol === EndOfLine.CRLF ? "\r\n" : "\n");
            if (fix) {
              const position = document.positionAt(document.offsetAt(span.start) + fix.offset);
              result.push(replacement(missingArms ? "Add missing match arms" : "Add missing field",
                document, diagnostic, new Range(position, position), fix.text));
            }
          }
        }
        if (!diagnostic.message.includes("`.copy()` is retired") ||
          !diagnostic.range.isSingleLine || !diagnostic.range.intersection(range)) continue;
        const source = document.getText(diagnostic.range);
        if (!source.endsWith(".copy()") || source.indexOf(".copy()") !== source.length - 7) continue;
        const start = document.positionAt(document.offsetAt(diagnostic.range.end) - 6);
        const editRange = new Range(start, diagnostic.range.end);
        result.push(replacement("Replace copy() with clone()", document, diagnostic, editRange, "clone()"));
        result.push(replacement("Replace copy() with to_owned()", document, diagnostic, editRange, "to_owned()"));
      }
      return result;
    },
  }, { providedCodeActionKinds: [CodeActionKind.QuickFix] });

  return Disposable.from(diagnostics, actions,
    commands.registerCommand("blood.lintFile", () => {
      const document = window.activeTextEditor?.document;
      if (document) return lint(document, true);
    }),
    workspace.onDidSaveTextDocument(document => {
      if (workspace.getConfiguration("blood", document.uri).get("lint.onSave")) void lint(document, false);
    }),
    workspace.onDidChangeTextDocument(({ document, contentChanges }) => {
      if (!contentChanges.length) return;
      pending.get(document.uri.toString())?.abort();
      diagnostics.delete(document.uri);
    }),
    workspace.onDidCloseTextDocument(document => {
      pending.get(document.uri.toString())?.abort();
      diagnostics.delete(document.uri);
      compilerFixDiagnostics.delete(document.uri.toString());
    }),
    { dispose: () => pending.forEach(abort => abort.abort()) });
}
