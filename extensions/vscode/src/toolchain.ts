import { execFile } from "node:child_process";
import { dirname, relative, sep } from "node:path";
import { RelativePattern, Uri, workspace } from "vscode";
import { findOnPath } from "./server";

const EXCLUDED = "**/{.git,.blood,node_modules,target}/**";

export function bloodSourceFiles(): Thenable<Uri[]> {
  return workspace.findFiles("**/*.blood", EXCLUDED);
}

export function bloodExecutable(resource?: Uri): string | undefined {
  const settings = workspace.getConfiguration("blood", resource);
  return settings.get<string>("compiler.path")
    || (settings.get("server.backend") === "compiler" ? settings.get<string>("server.path") : undefined)
    || process.env.BLOOD_COMPILER
    || findOnPath(process.env.PATH, process.platform, "blood");
}

export async function projectRoots(): Promise<Uri[]> {
  const manifests = (await workspace.findFiles("**/{workspace,package}.blood", EXCLUDED))
    .filter(uri => uri.scheme === "file");
  const workspaces = manifests.filter(uri => uri.path.endsWith("/workspace.blood"))
    .map(uri => dirname(uri.fsPath));
  return [...new Set(manifests.map(uri => dirname(uri.fsPath)).filter(folder =>
    !workspaces.some(parent => folder !== parent && Uri.file(folder).path.startsWith(Uri.file(parent).path + "/"))))]
    .map(folder => Uri.file(folder));
}

export async function testPackageTargets(root: Uri): Promise<{ folder: Uri; target: string }[]> {
  const workspaceManifest = await workspace.fs.stat(Uri.joinPath(root, "workspace.blood")).then(() => true, () => false);
  if (!workspaceManifest) return [];
  const manifests = await workspace.findFiles(new RelativePattern(root, "**/package.blood"), EXCLUDED);
  return manifests.filter(uri => uri.scheme === "file")
    .map(uri => Uri.file(dirname(uri.fsPath)))
    .filter(folder => folder.path.startsWith(root.path + "/"))
    .sort((a, b) => b.path.length - a.path.length)
    .map(folder => ({ folder, target: `./${relative(root.fsPath, folder.fsPath).split(sep).join("/")}/` }));
}

export async function bloodProject(resource: Uri): Promise<Uri | undefined> {
  return (await projectRoots()).filter(root => resource.path.startsWith(root.path + "/"))
    .sort((a, b) => b.path.length - a.path.length)[0];
}

export async function saveBloodProject(root: Uri): Promise<boolean> {
  const saved = await Promise.all(workspace.textDocuments
    .filter(document => document.isDirty && document.languageId === "blood"
      && document.uri.scheme === "file" && document.uri.path.startsWith(root.path + "/"))
    .map(async document => {
      if (await document.save() || !document.isDirty) return true;
      // A dirty buffer can already match the file on disk.
      const bytes = await workspace.fs.readFile(document.uri).then(value => value, () => undefined);
      return bytes !== undefined && Buffer.from(bytes).toString() === document.getText();
    }));
  return saved.every(Boolean);
}

export function runBlood(executable: string, args: string[], cwd: string, signal?: AbortSignal): Promise<string> {
  return new Promise((resolve, reject) => {
    execFile(executable, args, { cwd, signal, windowsHide: true, maxBuffer: 16 * 1024 * 1024 }, (error, stdout, stderr) => {
      // The compiler reports test failures and lint findings as JSON with a nonzero exit code.
      if (!error || (typeof error.code === "number" && stdout.trim())) {
        resolve(stdout);
      } else {
        reject(new Error(stderr.trim() || error.message));
      }
    });
  });
}
