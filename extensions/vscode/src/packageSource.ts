import { realpath } from "node:fs/promises";
import { Location, Uri, workspace, type Definition, type LocationLink } from "vscode";
import { isCachedPackageSource } from "./packageSourcePath";

export const PACKAGE_SOURCE_SCHEME = "blood-package";

export function registerPackageSource() {
  const targets = new Map<string, Uri>();
  const provider = workspace.registerTextDocumentContentProvider(PACKAGE_SOURCE_SCHEME, {
    async provideTextDocumentContent(uri) {
      const target = targets.get(uri.toString());
      if (!target) return "";
      return new TextDecoder().decode(await workspace.fs.readFile(target));
    },
  });
  const configuredCache = process.env.BLOOD_PKG_CACHE;
  let canonicalCache: Promise<string> | undefined;

  async function readonlyDefinitions(result: Definition | LocationLink[]): Promise<Definition | LocationLink[]> {
    if (configuredCache && !canonicalCache) {
      canonicalCache = realpath(configuredCache).catch(() => configuredCache);
    }
    const cache = await canonicalCache;
    function virtualUri(uri: Uri): Uri {
      if (uri.scheme !== "file" || workspace.getWorkspaceFolder(uri) ||
        !isCachedPackageSource(uri.fsPath, cache)) return uri;
      const virtual = uri.with({ scheme: PACKAGE_SOURCE_SCHEME });
      targets.set(virtual.toString(), uri);
      return virtual;
    }
    const location = (item: Location) => new Location(virtualUri(item.uri), item.range);
    if (!Array.isArray(result)) return location(result);
    if (result.every((item): item is LocationLink => "targetUri" in item)) {
      return result.map(item => ({ ...item, targetUri: virtualUri(item.targetUri) }));
    }
    return result.filter((item): item is Location => "uri" in item).map(location);
  }

  return { provider, readonlyDefinitions };
}
