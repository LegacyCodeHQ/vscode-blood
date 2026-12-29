import { basename } from "node:path";
import { CompletionItem, CompletionItemKind, Disposable, Hover, MarkdownString, Range, languages } from "vscode";
import { manifestFieldAt, manifestFieldCompletions, manifestFields } from "./manifestFields";

export function registerManifestEditing(): Disposable {
  const selector = [
    { language: "blood", scheme: "file", pattern: "**/package.blood" },
    { language: "blood", scheme: "file", pattern: "**/workspace.blood" },
  ];
  return Disposable.from(
    languages.registerCompletionItemProvider(selector, {
      provideCompletionItems(document, position) {
        const result = manifestFieldCompletions(basename(document.fileName), document.getText(), document.offsetAt(position));
        return result?.fields.map(key => {
          const item = new CompletionItem(key, CompletionItemKind.Field);
          item.documentation = new MarkdownString(manifestFields[result.tag][key]);
          item.range = new Range(document.positionAt(result.start), document.positionAt(result.end));
          item.insertText = result.hasColon ? key : key + ": ";
          return item;
        });
      },
    }),
    languages.registerHoverProvider(selector, {
      provideHover(document, position) {
        const field = manifestFieldAt(basename(document.fileName), document.getText(), document.offsetAt(position));
        if (field) return new Hover(new MarkdownString(field.description),
          new Range(document.positionAt(field.start), document.positionAt(field.end)));
      },
    }),
  );
}
