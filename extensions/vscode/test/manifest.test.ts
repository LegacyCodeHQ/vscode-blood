import { expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dir, "..");
const read = (path: string) => readFileSync(join(root, path), "utf8");
const manifest = JSON.parse(read("package.json"));

test("the manifest registers Blood files with their configuration and icon", () => {
  const [language] = manifest.contributes.languages;
  expect(language.id).toBe("blood");
  expect(language.extensions).toEqual([".blood"]);
  expect(() => JSON.parse(read(language.configuration))).not.toThrow();
  for (const icon of Object.values<string>(language.icon)) {
    expect(existsSync(join(root, icon))).toBe(true);
    // VS Code shows file icons in their own colors, so the drop uses Blood's red from blood-lang.org.
    expect(read(icon)).toContain('fill="#dc1f3a"');
  }
});

test("the VS Code types are no newer than the VS Code versions the extension supports", () => {
  // vsce refuses to package an extension whose @types/vscode is newer than engines.vscode.
  const engine = manifest.engines.vscode.replace(/^\^/, "");
  const types = manifest.devDependencies["@types/vscode"].replace(/^~/, "");
  expect(types).toBe(engine);
});

test("the manifest registers the bundled TextMate grammar for Blood", () => {
  const [grammar] = manifest.contributes.grammars;
  expect(grammar.language).toBe(manifest.contributes.languages[0].id);
  expect(grammar.scopeName).toBe("source.blood");
  expect(JSON.parse(read(grammar.path)).scopeName).toBe(grammar.scopeName);
  expect(read("syntaxes/LICENSE")).toContain("Copyright (c) 2026 Anomaly");
});

test("the extension's version matches the Blood release its grammar comes from", () => {
  const release = /anomalyco\/blood\/tree\/v([\d.]+)\/editors\/textmate/.exec(read("README.md"))?.[1];
  expect(manifest.version).toBe(release);
});

test("the bundle the manifest names is what the build writes", () => {
  expect(manifest.main).toBe("./dist/extension.js");
  expect(manifest.scripts.build).toContain("--outfile dist/extension.js");
  expect(manifest.scripts.build).toContain("--external vscode");
});

test("the Marketplace icon is a PNG of at least 128 pixels, on a banner of its color", () => {
  // The Marketplace refuses SVG icons and asks for 256x256 for high-resolution screens.
  expect(manifest.icon).toEndWith(".png");
  const png = readFileSync(join(root, manifest.icon));
  expect(png.subarray(1, 4).toString()).toBe("PNG");
  expect(png.readUInt32BE(16)).toBeGreaterThanOrEqual(256);
  expect(png.readUInt32BE(20)).toBeGreaterThanOrEqual(256);
  // blood-lang.org's background, which the icon also uses, so the icon blends into the banner.
  expect(manifest.galleryBanner).toEqual({ color: "#0a0a0a", theme: "dark" });
});
