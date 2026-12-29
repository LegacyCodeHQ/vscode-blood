import type { DiagnosticText } from "./lengthFix";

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
  const holes = new Set(Array.from(document.matchAll(/\$[A-Za-z_]\w*/g), match => match[0]));
  const arms = names.map(name => {
    // Blood's message spells bools and raw identifiers alike. Its wildcard hint
    // is valid for either, but must come after the existing cases.
    const pattern = name === "true" || name === "false" ? "_" :
      `.${/^[A-Z]/.test(name) ? name : "r#" + name} { .. }`;
    let hole = `$handle_${name}`;
    for (let suffix = 2; holes.has(hole); suffix++) hole = `$handle_${name}_${suffix}`;
    holes.add(hole);
    return `${pattern} => ${hole},`;
  });
  // A bool spelling can also name a raw enum variant. Put the wildcard last
  // and emit it once to avoid making another inserted pattern unreachable.
  const wildcard = arms.find(arm => arm.startsWith("_"));
  const entries = wildcard ? [...arms.filter(arm => !arm.startsWith("_")), wildcard] : arms;
  const lineStart = source.lastIndexOf("\n") + 1;
  const close = source.length - 1;
  const closingIndent = source.slice(lineStart, close);
  const ownLine = lineStart > 0 && /^[ \t]*$/.test(closingIndent);
  const bodyIndent = (ownLine ? closingIndent : baseIndent) + indent;
  const body = entries.map(entry => bodyIndent + entry + eol).join("");
  return ownLine
    ? { offset: lineStart, text: body }
    : { offset: close, text: eol + body + baseIndent };
}
