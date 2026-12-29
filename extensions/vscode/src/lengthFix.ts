export interface DiagnosticText {
  source?: string;
  code?: unknown;
  message: unknown;
}

export function isLengthDiagnostic(diagnostic: DiagnosticText): boolean {
  return diagnostic.source === "blood" && diagnostic.code === "unknown_field" &&
    typeof diagnostic.message === "string" &&
    diagnostic.message.includes("no `length` field") &&
    diagnostic.message.split("\n").some(line =>
      line.startsWith("hint: ") && line.includes("call `.len()` to get the length"));
}

export function lengthFixOffset(diagnostic: DiagnosticText, source: string, following: string,
  documentVersion: number, diagnosticVersion: number | undefined): number | undefined {
  if (diagnosticVersion !== documentVersion || !isLengthDiagnostic(diagnostic)) return;
  if (!/^[A-Za-z_]\w*(?:\.[A-Za-z_]\w*)*\.length$/.test(source) ||
    /^(?:\w|[ \t]*\()/.test(following)) return;
  return source.length - "length".length;
}
