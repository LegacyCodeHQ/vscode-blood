export interface DiagnosticText {
  source?: string;
  code?: unknown;
  message: unknown;
}

// Blood's reserved Keyword tokens. Context words may appear as names.
const keywords = new Set([
  "_", "namespace", "priv", "fn", "struct", "enum", "const", "test", "requires", "ensures",
  "view", "mut", "move", "let", "if", "else", "match", "loop", "for", "recur", "continue",
  "while", "return", "break", "region", "self", "Self", "true", "false",
]);

export function identifier(name: string): string {
  return keywords.has(name) ? "r#" + name : name;
}

export function typedHoles(document: string): (name: string) => string {
  const holes = new Set(Array.from(document.matchAll(/\$[A-Za-z_]\w*/g), match => match[0]));
  return name => {
    let hole = "$" + name;
    for (let suffix = 2; holes.has(hole); suffix++) hole = `$${name}_${suffix}`;
    holes.add(hole);
    return hole;
  };
}

export function insertBeforeClosingBrace(source: string, entries: string[],
  baseIndent: string, indent: string, eol: string): { offset: number; text: string } {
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
