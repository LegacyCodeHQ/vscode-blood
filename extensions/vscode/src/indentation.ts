import { languages, Range, TextEdit } from "vscode";
import { closingBraceIndent } from "./braceIndent";

export function registerIndentation() {
  return languages.registerOnTypeFormattingEditProvider({ language: "blood" }, {
    provideOnTypeFormattingEdits(document, position, character, _options, token) {
      if (character !== "}" || token.isCancellationRequested ||
        !/^[ \t]*\}$/.test(document.getText(new Range(position.line, 0, position.line, position.character)))) return;
      const offset = document.offsetAt(position);
      const edit = closingBraceIndent(document.getText(new Range(0, 0, position.line, position.character)), offset);
      if (edit) return [TextEdit.replace(new Range(document.positionAt(edit.from), document.positionAt(edit.to)), edit.text)];
    },
  }, "}");
}
