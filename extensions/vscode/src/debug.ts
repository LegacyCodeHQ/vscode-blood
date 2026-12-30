import { execFile } from "node:child_process";
import { randomUUID } from "node:crypto";
import { access, mkdtemp, realpath, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { CancellationToken, DebugAdapterExecutable, DebugAdapterTrackerFactory, DebugSession, Disposable, ProgressLocation, Uri, debug, extensions, window, workspace } from "vscode";
import { BloodDebugAdapter, CODELLDB_EXTENSION, CODELLDB_TYPE, debugAdapterConfiguration } from "./debugAdapter";
import { parseTestExecutable, testExportArguments } from "./debugTest";
import { findOnPath } from "./server";
import { bloodExecutable, bloodProject, projectRoots, runBlood, saveBloodProject } from "./toolchain";

const TYPE = "blood";
const launch = { type: TYPE, name: "Debug Blood program", request: "launch" };

interface DebugTestSession {
  root: Uri;
  name: string;
  seed?: string;
  token: CancellationToken;
  exitCode?: number;
  removeBuild?: () => Promise<void>;
}

const testSessions = new Map<string, DebugTestSession>();

export async function debugBloodTest(root: Uri, name: string, seed: string | undefined, token: CancellationToken) {
  if (token.isCancellationRequested) return { started: false };
  const id = randomUUID();
  const test: DebugTestSession = { root, name, seed, token };
  testSessions.set(id, test);
  let session: DebugSession | undefined;
  function stopIfCancelled() {
    if (token.isCancellationRequested && session) void debug.stopDebugging(session);
  }
  const started = debug.onDidStartDebugSession(active => {
    if (active.configuration.__bloodTest === id) {
      session = active;
      stopIfCancelled();
    }
  });
  let finish!: () => void;
  const finished = new Promise<void>(resolve => { finish = resolve; });
  const terminated = debug.onDidTerminateDebugSession(active => {
    if (active.configuration.__bloodTest === id) finish();
  });
  const cancelled = token.onCancellationRequested(stopIfCancelled);
  try {
    const launched = await debug.startDebugging(workspace.getWorkspaceFolder(root),
      { ...launch, name: `Blood: ${name}`, __bloodTest: id });
    if (!launched) return { started: false };
    await finished;
    return { started: true, exitCode: test.exitCode };
  } finally {
    started.dispose();
    terminated.dispose();
    cancelled.dispose();
    testSessions.delete(id);
    await test.removeBuild?.().catch(() => {});
  }
}

async function findLldbDap(): Promise<string | undefined> {
  const onPath = findOnPath(process.env.PATH, process.platform, "lldb-dap");
  if (onPath || process.platform !== "darwin") return onPath;
  return promisify(execFile)("/usr/bin/xcrun", ["--find", "lldb-dap"])
    .then(({ stdout }) => stdout.trim(), () => undefined);
}

async function findAdapter(resource: Uri): Promise<BloodDebugAdapter> {
  const settings = workspace.getConfiguration("blood", resource);
  if (settings.get("debug.adapter") === "codelldb") {
    const extension = extensions.getExtension(CODELLDB_EXTENSION);
    if (!extension) throw new Error(`Install and enable CodeLLDB (${CODELLDB_EXTENSION}) to use blood.debug.adapter = codelldb.`);
    await extension.activate();
    return { kind: "codelldb" };
  }
  const path = settings.get<string>("debug.adapterPath") || await findLldbDap();
  if (!path) throw new Error("Install lldb-dap or set blood.debug.adapterPath.");
  await access(path);
  return { kind: "lldb-dap", path };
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
      const test = typeof config.__bloodTest === "string" ? testSessions.get(config.__bloodTest) : undefined;
      const isCancelled = () => token?.isCancellationRequested || test?.token.isCancellationRequested;
      try {
        if (!workspace.isTrusted) throw new Error("Trust the workspace before building and debugging a Blood program.");
        if (process.platform === "win32") throw new Error("Blood source breakpoints require macOS or Linux.");
        const active = window.activeTextEditor?.document.uri;
        const inFolder = (uri: Uri) => !folder || uri.path === folder.uri.path || uri.path.startsWith(folder.uri.path + "/");
        const root = test?.root ?? (active && inFolder(active) ? await bloodProject(active) : undefined)
          ?? (await projectRoots()).find(inFolder);
        if (!root) throw new Error("Open the Blood package you want to debug.");
        const compiler = bloodExecutable(root);
        if (!compiler) throw new Error("Install Blood or set blood.compiler.path.");
        const adapter = await findAdapter(root);
        if (!await (test ? saveBloodProject(root) : workspace.saveAll()) || isCancelled()) return undefined;

        const buildDir = await mkdtemp(join(tmpdir(), "blood-debug-"));
        dir = buildDir;
        builds.add(dir);
        if (test) test.removeBuild = () => clean(buildDir);
        const program = join(dir, "program");
        const args = test ? testExportArguments(program, test.name, test.seed) : ["build", "--dev", "--symbols", "--json", "-o", program];
        if (!test && typeof config.entry === "string" && config.entry) {
          if (!/^[A-Za-z_]\w*(?:\.\w+)*$/.test(config.entry)) throw new Error("Use a qualified Blood function name for entry.");
          args.push(config.entry);
        }
        const abort = new AbortController();
        const listener = token?.onCancellationRequested(() => abort.abort());
        const testListener = test?.token.onCancellationRequested(() => abort.abort());
        let testLaunch: ReturnType<typeof parseTestExecutable> | undefined;
        try {
          if (isCancelled()) abort.abort();
          await window.withProgress({ location: ProgressLocation.Notification,
            title: test ? "Building Blood test for debugging" : "Building Blood debug program" }, async () => {
            const result = await runBlood(compiler, args, root.fsPath, abort.signal);
            if (test) {
              testLaunch = parseTestExecutable(result, program, test.name);
            } else {
              const report = JSON.parse(result);
              if (!report.ok) {
                output.appendLine((report.diagnostics ?? [report.message ?? result]).join("\n"));
                output.show(true);
                throw new Error("Blood could not build the debug program. See Blood Debug output.");
              }
            }
            await access(program);
          });
        } finally {
          listener?.dispose();
          testListener?.dispose();
        }
        if (isCancelled()) {
          await clean(dir);
          return undefined;
        }
        const canonicalRoot = await realpath(root.fsPath);
        return {
          ...config, program, cwd: config.cwd || root.fsPath, ...testLaunch,
          ...debugAdapterConfiguration(adapter, root.fsPath, canonicalRoot), __bloodBuild: dir,
        };
      } catch (error) {
        await clean(dir);
        if (!isCancelled()) void window.showErrorMessage(`Blood debugger: ${String(error)}`);
        return undefined;
      }
    },
  });
  const factory = debug.registerDebugAdapterDescriptorFactory(TYPE, {
    createDebugAdapterDescriptor(session) {
      return new DebugAdapterExecutable(session.configuration.__bloodAdapter);
    },
  });
  const testTracker: DebugAdapterTrackerFactory = {
    createDebugAdapterTracker(session) {
      const test = testSessions.get(session.configuration.__bloodTest);
      if (!test) return;
      return {
        onDidSendMessage(message) {
          if (message?.type === "event" && message.event === "exited" && Number.isInteger(message.body?.exitCode)) {
            test.exitCode = message.body.exitCode;
          }
        },
      };
    },
  };
  return Disposable.from(provider, factory, output,
    debug.registerDebugAdapterTrackerFactory(TYPE, testTracker),
    debug.registerDebugAdapterTrackerFactory(CODELLDB_TYPE, testTracker),
    debug.onDidTerminateDebugSession(session => {
      void clean(session.configuration.__bloodBuild).catch(() => {});
    }),
    { dispose: () => { for (const dir of builds) void clean(dir).catch(() => {}); } });
}
