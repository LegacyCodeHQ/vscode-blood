import { resolve } from "node:path";

interface DefinitionSource {
  name: string;
  text: string;
  file?: string;
}

type AskCompiler = (args: string[]) => Promise<string>;

export function definitionAt(source: string, offset: number, definitions: readonly DefinitionSource[]): string | undefined {
  const cursor = source.slice(0, offset).replaceAll("\r\n", "\n").length;
  const content = source.replaceAll("\r\n", "\n");
  let found: string | undefined;
  for (const { name, text } of definitions) {
    // `blood show` prefixes captured item text with its namespace.
    const declaration = text.replaceAll("\r\n", "\n").replace(/^namespace[^\n]*\n/, "").trim();
    if (!declaration) continue;
    const start = content.indexOf(declaration);
    if (start < 0 || content.indexOf(declaration, start + 1) >= 0 ||
      cursor < start || cursor >= start + declaration.length) continue;
    if (found !== undefined) return undefined;
    found = name;
  }
  return found;
}

export async function reachingTarget(ask: AskCompiler, root: string, file: string, source: string, offset: number) {
  const localFile = resolve(root, file);
  const listing = JSON.parse(await ask(["map", "--file", file, "--all", "--json"]));
  if (!Array.isArray(listing)) {
    throw new Error(listing?.message || listing?.diagnostics?.[0] || "Blood did not return a definition list.");
  }
  const names = [...new Set<string>(listing.flatMap(entry =>
    typeof entry?.name === "string" && typeof entry.file === "string" && resolve(root, entry.file) === localFile &&
    entry.kind !== "test" && entry.kind !== "prop" ? [entry.name] : []))];
  const definitions: DefinitionSource[] = [];
  // Keep the argument list and each CLI response bounded for large files.
  for (let i = 0; i < names.length; i += 64) {
    const batch = names.slice(i, i + 64);
    const shown = JSON.parse(await ask(["show", "--json", ...batch]));
    const items = Array.isArray(shown?.items) ? shown.items : [shown];
    for (const item of items) {
      if (typeof item?.name === "string" && batch.includes(item.name) && typeof item.text === "string" &&
        (item.file === undefined || typeof item.file === "string" && resolve(root, item.file) === localFile)) {
        definitions.push(item);
      }
    }
  }
  return definitionAt(source, offset, definitions);
}

export function reachingTestNames(report: {
  listing?: boolean;
  choices?: { name: string }[];
  refusals?: { why: string }[];
  message?: string;
} | null): string[] {
  if (!report?.listing || !Array.isArray(report.choices)) {
    throw new Error(report?.message || "Blood did not return the list of reaching tests.");
  }
  const refusal = report.refusals?.find(entry => entry.why !== "no matching tests");
  if (refusal) throw new Error(refusal.why);
  return [...new Set(report.choices.map(choice => choice.name))];
}
