interface Code {
  braces: number[];
}

interface Quoted {
  end: string;
  escapes: boolean;
  interpolates: boolean;
}

export function closingBraceIndent(source: string, after: number): { from: number; to: number; text: string } | undefined {
  const to = after - 1;
  if (source[to] !== "}") return;
  const from = source.lastIndexOf("\n", to - 1) + 1;
  const indent = source.slice(from, to);
  if (!/^[ \t]*$/.test(indent)) return;
  const open = matchingOpenBrace(source, to);
  if (open === undefined) return;
  const openingLine = source.lastIndexOf("\n", open - 1) + 1;
  const text = /^[ \t]*/.exec(source.slice(openingLine, open))![0];
  if (indent !== text) return { from, to, text };
}

function matchingOpenBrace(source: string, close: number): number | undefined {
  const scopes: (Code | Quoted)[] = [{ braces: [] }];
  const prefixedString = /r(#*)"|[bc]"/y;
  for (let at = 0; at < close;) {
    const current = scopes[scopes.length - 1];
    const char = source[at];
    if ("end" in current) {
      if (current.escapes && char === "\\") {
        at += 2;
      } else if (source.startsWith(current.end, at)) {
        at += current.end.length;
        scopes.pop();
      } else if (current.interpolates && source.startsWith("${", at)) {
        at += 2;
        scopes.push({ braces: [] });
      } else {
        at += current.interpolates && source.startsWith("$$", at) ? 2 : 1;
      }
    } else if (source.startsWith("//", at)) {
      const nextLine = source.indexOf("\n", at + 2);
      if (nextLine < 0 || nextLine >= close) return;
      at = nextLine + 1;
    } else if (char === '"' || char === "'") {
      const end = source.startsWith('"""', at) ? '"""' : char;
      scopes.push({ end, escapes: true, interpolates: char === '"' });
      at += end.length;
    } else if ((char === "r" || char === "b" || char === "c") && (at === 0 || !/[\w#]/.test(source[at - 1]))) {
      prefixedString.lastIndex = at;
      const prefix = prefixedString.exec(source);
      if (prefix) {
        scopes.push({ end: '"' + (prefix[1] ?? ""), escapes: char !== "r", interpolates: false });
        at = prefixedString.lastIndex;
      } else {
        at++;
      }
    } else {
      if (char === "{") current.braces.push(at);
      if (char === "}" && current.braces.pop() === undefined && scopes.length > 1) scopes.pop();
      at++;
    }
  }
  const current = scopes[scopes.length - 1];
  if ("braces" in current) return current.braces.at(-1);
}
