import { execFile } from "node:child_process";
import { access, mkdtemp, realpath, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { DebugAdapterExecutable, Disposable, ProgressLocation, Uri, debug, window, workspace } from "vscode";
import { findOnPath } from "./server";
import { bloodExecutable, bloodProject, projectRoots, runBlood } from "./toolchain";

const TYPE = "blood";
const launch = { type: TYPE, name: "Debug Blood program", request: "launch" };

async function findAdapter(resource: Uri): Promise<string | undefined> {
  const configured = workspace.getConfiguration("blood", resource).get<string>("debug.adapterPath");
  if (configured) return configured;
  const onPath = findOnPath(process.env.PATH, process.platform, "lldb-dap");
  if (onPath || process.platform !== "darwin") return onPath;
  return promisify(execFile)("/usr/bin/xcrun", ["--find", "lldb-dap"])
    .then(({ stdout }) => stdout.trim(), () => undefined);
}

export function registerDebugging(): Disposable {
  const builds = new Set<string>();
  const output = window.createOutputChannel("Blood Debug");
  const clean = async (dir: unknown) => {
    if (typeof dir === "string" && builds.delete(dir)) await rm(dir, { recursive: true, force: true });
  };
  const provider = debug.registerDebugConfigurationProvider(TYPE, {
    provideDebugConfigurations: () => [launch],
    resolveDebugConfiguration: (_folder, config) => config.type ? config : { ...config, ...launch },
    async resolveDebugConfigurationWithSubstitutedVariables(folder, config, token) {
      let dir: string | undefined;
      try {
        if (!workspace.isTrusted) throw new Error("Trust the workspace before building and debugging a Blood program.");
        if (process.platform === "win32") throw new Error("Blood source breakpoints require macOS or Linux.");
        const active = window.activeTextEditor?.document.uri;
        const inFolder = (uri: Uri) => !folder || uri.path === folder.uri.path || uri.path.startsWith(folder.uri.path + "/");
        const root = (active && inFolder(active) ? await bloodProject(active) : undefined)
          ?? (await projectRoots()).find(inFolder);
        if (!root) throw new Error("Open the Blood package you want to debug.");
        const compiler = bloodExecutable(root);
        if (!compiler) throw new Error("Install Blood or set blood.compiler.path.");
        const adapter = await findAdapter(root);
        if (!adapter) throw new Error("Install lldb-dap or set blood.debug.adapterPath.");
        await access(adapter);
        if (!await workspace.saveAll() || token?.isCancellationRequested) return undefined;

        const buildDir = await mkdtemp(join(tmpdir(), "blood-debug-"));
        dir = buildDir;
        builds.add(dir);
        const program = join(dir, "program");
        const args = ["build", "--dev", "--symbols", "--json", "-o", program];
        if (typeof config.entry === "string" && config.entry) {
          if (!/^[A-Za-z_]\w*(?:\.\w+)*$/.test(config.entry)) throw new Error("Use a qualified Blood function name for entry.");
          args.push(config.entry);
        }
        const abort = new AbortController();
        const listener = token?.onCancellationRequested(() => abort.abort());
        try {
          if (token?.isCancellationRequested) abort.abort();
          await window.withProgress({ location: ProgressLocation.Notification, title: "Building Blood debug program" }, async () => {
            const result = await runBlood(compiler, args, root.fsPath, abort.signal);
            const report = JSON.parse(result);
            if (!report.ok) {
              output.appendLine((report.diagnostics ?? [report.message ?? result]).join("\n"));
              output.show(true);
              throw new Error("Blood could not build the debug program. See Blood Debug output.");
            }
            await access(program);
          });
        } finally {
          listener?.dispose();
        }
        if (token?.isCancellationRequested) {
          await clean(dir);
          return undefined;
        }
        const canonicalRoot = await realpath(root.fsPath);
        const sourceMap = canonicalRoot === root.fsPath ? [[".", root.fsPath]]
          : [[canonicalRoot, root.fsPath], [".", root.fsPath]];
        return {
          ...config, program, cwd: config.cwd || root.fsPath, sourceMap,
          __bloodAdapter: adapter, __bloodBuild: dir,
        };
      } catch (error) {
        await clean(dir);
        if (!token?.isCancellationRequested) void window.showErrorMessage(`Blood debugger: ${String(error)}`);
        return undefined;
      }
    },
  });
  const factory = debug.registerDebugAdapterDescriptorFactory(TYPE, {
    createDebugAdapterDescriptor(session) {
      return new DebugAdapterExecutable(session.configuration.__bloodAdapter);
    },
  });
  return Disposable.from(provider, factory, output,
    debug.onDidTerminateDebugSession(session => {
      if (session.type === TYPE) void clean(session.configuration.__bloodBuild).catch(() => {});
    }),
    { dispose: () => { for (const dir of builds) void clean(dir).catch(() => {}); } });
}
