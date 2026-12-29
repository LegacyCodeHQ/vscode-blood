export function standardLibrarySymbol(line: string, column: number): string | undefined {
  for (const match of line.matchAll(/(?<![\w.#])std(?:\.[A-Za-z_]\w*)+/g)) {
    if (match.index <= column && column < match.index + match[0].length) return match[0];
  }
}

export function standardLibrarySource(result: unknown, symbol: string) {
  if (!result || typeof result !== "object") return;
  const { ok, name, hash, text } = result as Record<string, unknown>;
  if (ok !== true || name !== symbol || typeof hash !== "string" || !/^[a-f\d]+$/.test(hash) ||
    typeof text !== "string" || !text.trim()) return;
  const lines = text.split("\n");
  const member = symbol.slice(symbol.lastIndexOf(".") + 1);
  for (const [line, source] of lines.entries()) {
    const declaration = /^\s*(?:(?:pub|priv|linear|copy|shareable)\s+)*(?:fn|struct|enum|const|trait|service|layer|bundle|type)\s+([\w.]+)/.exec(source);
    if (declaration && declaration[1].split(".").at(-1) === member) {
      const character = declaration[0].length - member.length;
      return { hash, text, line, character };
    }
  }
  return { hash, text, line: 0, character: 0 };
}
