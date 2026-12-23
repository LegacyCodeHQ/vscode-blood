import { afterAll, expect, test } from "bun:test";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { compilerServer, findOnPath, installServer, releaseUrl, SERVER_VERSION, target } from "../src/server.ts";

const repo = join(import.meta.dir, "../../..");
const scratch = mkdtempSync(join(tmpdir(), "blood-vscode-"));
afterAll(() => rmSync(scratch, { recursive: true, force: true }));

test("the extension downloads every platform the release workflow builds", () => {
  const workflow = readFileSync(join(repo, ".github/workflows/blood-language-server-release.yml"), "utf8");
  const built = [...workflow.matchAll(/target: ([a-z0-9_-]+) \}/g)].map(m => m[1]).sort();
  const platforms = ["darwin-arm64", "darwin-x64", "linux-x64", "linux-arm64", "win32-x64"];
  expect(platforms.map(p => target(...(p.split("-") as [string, string]))).sort()).toEqual(built);
  expect(target("freebsd", "x64")).toBeUndefined();
});

test("the pinned server version is the server's version", () => {
  const cargo = readFileSync(join(repo, "blood-language-server/Cargo.toml"), "utf8");
  expect(SERVER_VERSION).toBe(/^version = "([^"]+)"$/m.exec(cargo)![1]);
});

test("release URLs name the tag and the platform's archive", () => {
  expect(releaseUrl("0.0.1", "aarch64-apple-darwin")).toBe(
    "https://github.com/LegacyCodeHQ/tree-sitter-blood/releases/download/blood-language-server%2Fv0.0.1/blood-language-server-aarch64-apple-darwin.tar.gz");
  expect(releaseUrl("0.0.1", "x86_64-pc-windows-msvc")).toEndWith("/blood-language-server-x86_64-pc-windows-msvc.zip");
});

test("the server on PATH is found", () => {
  const bin = join(scratch, "bin");
  mkdirSync(bin);
  writeFileSync(join(bin, "blood-language-server"), "");
  expect(findOnPath(`/nowhere:${bin}`, "darwin")).toBe(join(bin, "blood-language-server"));
  expect(findOnPath("/nowhere", "darwin")).toBeUndefined();
});

test("the compiler backend launches Blood with the lsp subcommand", () => {
  const bin = join(scratch, "compiler-bin");
  mkdirSync(bin);
  const blood = join(bin, "blood");
  writeFileSync(blood, "");
  expect(compilerServer(undefined, ["/nowhere", bin].join(delimiter), "darwin"))
    .toEqual({ command: blood, args: ["lsp"] });
  expect(compilerServer("/custom/blood", bin, "darwin"))
    .toEqual({ command: "/custom/blood", args: ["lsp"] });

  const bloodExe = join(bin, "blood.exe");
  writeFileSync(bloodExe, "");
  expect(compilerServer(undefined, bin, "win32")).toEqual({ command: bloodExe, args: ["lsp"] });
  expect(() => compilerServer(undefined, "", "darwin")).toThrow("set blood.server.path");
});

test("a download is unpacked, made executable, reused, and replaces older versions", async () => {
  const archiveDir = join(scratch, "archive");
  mkdirSync(archiveDir);
  writeFileSync(join(archiveDir, "blood-language-server"), "#!/bin/sh\n");
  execFileSync("tar", ["-czf", join(scratch, "server.tar.gz"), "-C", archiveDir, "blood-language-server"]);
  let downloads = 0;
  const server = Bun.serve({ port: 0, fetch: () => { downloads += 1; return new Response(Bun.file(join(scratch, "server.tar.gz"))); } });
  try {
    const storage = join(scratch, "storage");
    mkdirSync(join(storage, "blood-language-server-v0.0.0"), { recursive: true });
    const url = `http://localhost:${server.port}/blood-language-server-x.tar.gz`;

    const binary = await installServer(storage, "9.9.9", url, "darwin");
    expect(binary).toBe(join(storage, "blood-language-server-v9.9.9", "blood-language-server"));
    expect(statSync(binary).mode & 0o111).not.toBe(0);
    expect(() => statSync(join(storage, "blood-language-server-v0.0.0"))).toThrow();

    expect(await installServer(storage, "9.9.9", url, "darwin")).toBe(binary);
    expect(downloads).toBe(1);
  } finally {
    server.stop(true);
  }
});
