import { type DiagnosticText, identifier, insertBeforeClosingBrace, typedHoles } from "./compilerFix";

function missingField(diagnostic: DiagnosticText): string | undefined {
  if (diagnostic.source !== "blood" || diagnostic.code !== "missing_struct_field" ||
    typeof diagnostic.message !== "string") return;
  const bare = /^rejected missing_struct_field: ([A-Za-z_]\w*)$/.exec(diagnostic.message);
  const typed = /^rejected missing_struct_field: missing field `([A-Za-z_]\w*): [^\r\n]+` in `[^`\r\n]+`$/
    .exec(diagnostic.message);
  return (bare ?? typed)?.[1];
}

export function isFieldDiagnostic(diagnostic: DiagnosticText): boolean {
  return missingField(diagnostic) !== undefined;
}

export function fieldFix(diagnostic: DiagnosticText, source: string, document: string,
  baseIndent: string, indent: string, eol: string): { offset: number; text: string } | undefined {
  const name = missingField(diagnostic);
  // The same diagnostic also covers labeled arguments and braceless variants.
  if (!name || !source.endsWith("}") || !source.includes("{") ||
    !/^(?:\.\s*\{|\.?(?:r#)?[A-Za-z_]\w*\s*[.{<])/.test(source)) return;
  const hole = typedHoles(document)("field_" + name);
  return insertBeforeClosingBrace(source, [`${identifier(name)}: ${hole},`], baseIndent, indent, eol);
}
