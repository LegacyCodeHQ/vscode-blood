// Finds or downloads blood-language-server. Nothing here uses VS Code's API, so tests run it
// directly.
//
// The extension downloads the release tagged blood-language-server/v<SERVER_VERSION>, built by
// .github/workflows/blood-language-server-release.yml. `bun run sync-server-version` keeps
// SERVER_VERSION equal to the version in blood-language-server/Cargo.toml.

import { execFile } from "node:child_process";
import { existsSync } from "node:fs";
import { chmod, mkdir, readdir, rm, writeFile } from "node:fs/promises";
import { delimiter, join } from "node:path";
import { promisify } from "node:util";

/** The server release to download. Set by `bun run sync-server-version`. */
export const SERVER_VERSION = "0.0.2";

const SERVER = "blood-language-server";
const REPOSITORY = "LegacyCodeHQ/tree-sitter-blood";

/** The release archive's target name for a platform, as the release workflow builds it. */
export function target(platform: string, arch: string): string | undefined {
  return ({
    "darwin-arm64": "aarch64-apple-darwin",
    "darwin-x64": "x86_64-apple-darwin",
    "linux-x64": "x86_64-unknown-linux-gnu",
    "linux-arm64": "aarch64-unknown-linux-gnu",
    "win32-x64": "x86_64-pc-windows-msvc",
  } as Record<string, string>)[`${platform}-${arch}`];
}

/** Where the archive for a platform target is published. */
export function releaseUrl(version: string, target: string): string {
  const archive = target.includes("windows") ? "zip" : "tar.gz";
  const tag = encodeURIComponent(`${SERVER}/v${version}`);
  return `https://github.com/${REPOSITORY}/releases/download/${tag}/${SERVER}-${target}.${archive}`;
}

function executable(platform: string, name = SERVER): string {
  return platform === "win32" ? `${name}.exe` : name;
}

/** The server on PATH, if there is one. */
export function findOnPath(path: string | undefined, platform: string, name = SERVER): string | undefined {
  for (const directory of (path ?? "").split(delimiter)) {
    const candidate = join(directory, executable(platform, name));
    if (directory && existsSync(candidate)) return candidate;
  }
}

export function compilerServer(
  configured: string | undefined,
  path: string | undefined,
  platform: string,
): { command: string; args: string[] } {
  const command = configured || findOnPath(path, platform, "blood");
  if (!command) {
    throw new Error("Install Blood and add it to PATH, or set blood.server.path to the Blood executable.");
  }
  return { command, args: ["lsp"] };
}

/**
 * The downloaded server for `version` in `storage`, downloading it from `url` first if it is not
 * there yet. Servers of other versions are removed afterwards.
 */
export async function installServer(storage: string, version: string, url: string, platform: string): Promise<string> {
  const directory = join(storage, `${SERVER}-v${version}`);
  const binary = join(directory, executable(platform));
  if (existsSync(binary)) return binary;

  const response = await fetch(url);
  if (!response.ok) throw new Error(`downloading ${url} failed: ${response.status} ${response.statusText}`);
  await mkdir(directory, { recursive: true });
  const archive = join(directory, url.endsWith(".zip") ? "server.zip" : "server.tar.gz");
  await writeFile(archive, new Uint8Array(await response.arrayBuffer()));
  // tar ships with macOS, Linux and Windows 10 and later, and on Windows it also reads zip files.
  await promisify(execFile)("tar", ["-xf", archive, "-C", directory]);
  await rm(archive);
  if (!existsSync(binary)) throw new Error(`${url} has no ${executable(platform)}`);
  await chmod(binary, 0o755);

  for (const entry of await readdir(storage)) {
    if (entry.startsWith(SERVER) && entry !== `${SERVER}-v${version}`) {
      await rm(join(storage, entry), { recursive: true, force: true });
    }
  }
  return binary;
}
