import { type DiagnosticText, identifier, insertBeforeClosingBrace, typedHoles } from "./compilerFix";

function missingVariants(diagnostic: DiagnosticText): string[] | undefined {
  if (diagnostic.source !== "blood" || diagnostic.code !== "non_exhaustive_match" ||
    typeof diagnostic.message !== "string") return;
  const message = /^rejected non_exhaustive_match: no arm matches (`[A-Za-z_]\w*`(?:, `[A-Za-z_]\w*`)*); add an arm for each, or a `_ =>` arm$/.exec(diagnostic.message);
  return message?.[1].split(", ").map(name => name.slice(1, -1));
}

export function isMatchDiagnostic(diagnostic: DiagnosticText): boolean {
  return missingVariants(diagnostic) !== undefined;
}

export function matchFix(diagnostic: DiagnosticText, source: string, document: string,
  baseIndent: string, indent: string, eol: string): { offset: number; text: string } | undefined {
  const names = missingVariants(diagnostic);
  if (!names || !/^match\b/.test(source) || !source.endsWith("}")) return;
  const hole = typedHoles(document);
  const arms = names.map(name => {
    // Blood's message spells bools and raw identifiers alike. Its wildcard hint
    // is valid for either, but must come after the existing cases.
    const pattern = name === "true" || name === "false" ? "_" : `.${identifier(name)} { .. }`;
    return `${pattern} => ${hole("handle_" + name)},`;
  });
  // A bool spelling can also name a raw enum variant. Put the wildcard last
  // and emit it once to avoid making another inserted pattern unreachable.
  const wildcard = arms.find(arm => arm.startsWith("_"));
  const entries = wildcard ? [...arms.filter(arm => !arm.startsWith("_")), wildcard] : arms;
  return insertBeforeClosingBrace(source, entries, baseIndent, indent, eol);
}
