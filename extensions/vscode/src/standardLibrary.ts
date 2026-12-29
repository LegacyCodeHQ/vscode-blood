import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Location, Position, Uri, workspace, type CancellationToken, type TextDocument } from "vscode";
import { standardLibrarySource, standardLibrarySymbol } from "./standardLibrarySource";
import { bloodExecutable, bloodProject, runBlood } from "./toolchain";

export const STANDARD_LIBRARY_SCHEME = "blood-stdlib";

export function registerStandardLibrary() {
  const sources = new Map<string, string>();
  const provider = workspace.registerTextDocumentContentProvider(STANDARD_LIBRARY_SCHEME, {
    provideTextDocumentContent: uri => sources.get(uri.toString()) ?? "",
  });

  async function definition(document: TextDocument, position: Position, token: CancellationToken,
    confirmSymbol: (symbol: string) => Promise<boolean>): Promise<Location | undefined> {
    if (!workspace.isTrusted || document.uri.scheme !== "file" || token.isCancellationRequested) return;
    const symbol = standardLibrarySymbol(document.lineAt(position.line).text, position.character);
    if (!symbol) return;
    const version = document.version;
    const compiler = bloodExecutable(document.uri);
    if (!compiler || !await confirmSymbol(symbol) || token.isCancellationRequested || document.version !== version) return;
    const project = await bloodProject(document.uri);
    if (!project || token.isCancellationRequested) return;
    const abort = new AbortController();
    const subscription = token.onCancellationRequested(() => abort.abort());
    const timer = setTimeout(() => abort.abort(), 8000);
    let scratch: string | undefined;
    try {
      scratch = await mkdtemp(join(tmpdir(), "blood-stdlib-"));
      const output = await runBlood(compiler, ["show", "--json", "--frozen", "--db", join(scratch, "db"), symbol],
        project.fsPath, abort.signal);
      if (abort.signal.aborted || document.isClosed || document.version !== version) return;
      const source = standardLibrarySource(JSON.parse(output), symbol);
      if (!source) return;
      const uri = Uri.from({ scheme: STANDARD_LIBRARY_SCHEME, path: "/" + symbol + ".blood", query: source.hash });
      sources.set(uri.toString(), source.text);
      return new Location(uri, new Position(source.line, source.character));
    } catch {
      // A compiler without the declaration or an available stdlib catalog has no destination.
      return;
    } finally {
      clearTimeout(timer);
      subscription.dispose();
      if (scratch) await rm(scratch, { recursive: true, force: true }).catch(() => {});
    }
  }

  return { provider, definition };
}
