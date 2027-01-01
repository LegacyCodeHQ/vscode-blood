import { randomUUID } from "node:crypto";
import { basename, isAbsolute, join, relative } from "node:path";
import { readFile, realpath, stat } from "node:fs/promises";
import { CancellationToken, CancellationTokenSource, Disposable, Location, ProgressLocation, Range, TestItem, TestMessage, TestRun, TestRunProfile, TestRunProfileKind, TestRunRequest, TestTag, Uri, WorkspaceEdit, commands, env, tests, window, workspace } from "vscode";
import { changedTestFiles, continuousTests, continuousTestSelection } from "./continuousTests";
import { debugBloodTest } from "./debug";
import { supportsTestExport } from "./debugTest";
import { reachingTarget, reachingTestNames } from "./reachingTests";
import { bloodExecutable, bloodProject, bloodSourceFiles, projectRoots, runBlood, saveBloodProject, testPackageTargets } from "./toolchain";
import { fixedTestProfiles, testProfileArgs } from "./testProfileArgs";
import { recordTestReplay, replayTestArguments, replayTestCommand, type ReplayInput, type ReplayWitnesses, type TestReplay, type TestReplayMode } from "./testReplay";
import { isSnapshotMismatch, previewTestSnapshot, SNAPSHOT_MESSAGE } from "./testSnapshot";
import { scopedTestEntries, testRunSelection, type TestEntry } from "./testSelection";
import { formatTestTrace, type TestTrace } from "./testTrace";

interface Choice {
  name: string;
  engine?: string;
  refusal?: string;
  observation?: TestTrace & ReplayWitnesses & {
    stop: string;
    detail?: string;
    stdout?: string;
    stderr?: string;
    rerun?: string;
  };
}

interface TestReport extends TestReplayMode {
  choices?: Choice[];
  exclusions?: { name: string; why: string }[];
  refusals?: { name: string; why: string }[];
  message?: string;
}

interface Case {
  root: Uri;
  name: string;
  item: TestItem;
  target?: string;
  replay?: TestReplay;
}

interface RunOptions {
  replay?: ReplayInput;
  trace?: boolean;
  args?: readonly string[];
  continuous?: { paths: ReadonlySet<string>; snapshots: Map<string, string> };
}

function selectedCases(request: TestRunRequest, cases: Iterable<Case>): Case[] {
  const includes = (items: readonly TestItem[], item: TestItem): boolean =>
    items.some(candidate => candidate.id === item.id) || (item.parent !== undefined && includes(items, item.parent));
  return [...cases].filter(({ item }) =>
    (!request.include || includes(request.include, item)) && !includes(request.exclude ?? [], item));
}

async function fileStamp(path: string): Promise<string | undefined | null> {
  try {
    const info = await stat(Uri.parse(path).fsPath, { bigint: true });
    return info.isFile() ? `${info.ino}:${info.size}:${info.mtimeNs}:${info.ctimeNs}` : undefined;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "ENOENT" ? undefined : null;
  }
}

function reportCase(run: TestRun, test: Case, choice?: Choice, trace = false): void {
  const observation = choice?.observation;
  for (const text of [observation?.stdout, observation?.stderr, observation?.rerun,
    trace ? formatTestTrace(observation) : undefined]) {
    if (text) run.appendOutput(text.replace(/\r?\n/g, "\r\n") + "\r\n", undefined, test.item);
  }
  if (observation?.stop === "Complete") {
    run.passed(test.item);
  } else {
    const message = new TestMessage(observation?.detail || choice?.refusal || observation?.stop || "Blood did not report a result for this test.");
    if (test.item.uri && test.item.range) message.location = new Location(test.item.uri, test.item.range);
    if (isSnapshotMismatch(observation?.detail)) message.contextValue = SNAPSHOT_MESSAGE;
    run.failed(test.item, message);
  }
}

export function registerTesting(): Disposable {
  const controller = tests.createTestController("blood", "Blood");
  const cases = new Map<string, Case>();
  const watcher = workspace.createFileSystemWatcher("**/*.blood");
  const continuousSessions = new Set<CancellationTokenSource>();
  const nativeDebug = new TestTag("native-debug");
  let debugProfile: TestRunProfile | undefined;
  let discovery: Promise<void> | undefined;

  async function refresh(): Promise<void> {
    if (!workspace.isTrusted) return;
    const roots = await projectRoots();
    const nextCases = new Map<string, Case>();
    const projects: TestItem[] = [];
    for (const root of roots) {
      const relativePath = workspace.asRelativePath(root, true);
      const label = !relativePath || isAbsolute(relativePath) ? basename(root.fsPath) : relativePath;
      const project = controller.createTestItem(root.toString(), label, root);
      projects.push(project);
      const compiler = bloodExecutable(root);
      if (!compiler) {
        project.error = "Set blood.compiler.path or install Blood on PATH to discover tests.";
        continue;
      }
      try {
        const [listing, canDebug, packages] = await Promise.all([
          runBlood(compiler, ["map", "--kind", "test", "--all", "--json"], root.fsPath)
            .then(output => {
              const entries: TestEntry[] = JSON.parse(output);
              if (!Array.isArray(entries)) throw new Error("Blood did not return a workspace test list.");
              return entries;
            }).catch((error: unknown) => error),
          process.platform === "darwin" || process.platform === "linux"
            ? runBlood(compiler, ["test", "--help"], root.fsPath, AbortSignal.timeout(5000))
              .then(supportsTestExport, () => false)
            : false,
          testPackageTargets(root),
        ]);
        let entries: TestEntry[];
        if (Array.isArray(listing)) {
          entries = listing;
        } else {
          // Keep already discovered tests visible after an edit breaks a
          // workspace. On a cold open, ask Blood to list each package.
          const known = controller.items.get(project.id);
          if (known?.children.size) throw listing;
          entries = [];
          for (const { target } of packages) {
            const scoped = await runBlood(compiler, ["test", "--list", "--json", target], root.fsPath)
              .then(scopedTestEntries).catch(() => undefined);
            if (scoped) entries.push(...scoped);
          }
          if (!entries.length) throw listing;
          project.error = "Blood could only list tests from some workspace packages.";
        }
        const files = new Map<string, { item: TestItem; source: string }>();
        for (const entry of entries) {
          if (typeof entry.name !== "string" || typeof entry.file !== "string") continue;
          const uri = Uri.joinPath(root, entry.file);
          if (!uri.path.startsWith(root.path + "/")) continue;
          let file = files.get(entry.file);
          if (!file) {
            const item = controller.createTestItem(uri.toString(), entry.file, uri);
            const source = await workspace.fs.readFile(uri).then(bytes => Buffer.from(bytes).toString(), () => "");
            files.set(entry.file, file = { item, source });
            project.children.add(item);
          }
          const id = JSON.stringify([root.toString(), entry.name]);
          const item = controller.createTestItem(id, entry.name, uri);
          if (canDebug) {
            project.tags = [nativeDebug];
            file.item.tags = [nativeDebug];
            item.tags = [nativeDebug];
          }
          // The compiler identifies the declaration and file. Use its quoted name to add a gutter range.
          const declaration = [...file.source.matchAll(/^\s*(?:test|prop)\s+"((?:[^"\\\r\n]|\\.)*)"/gm)]
            .find(match => entry.name.endsWith("." + match[1]) || entry.name === match[1]);
          if (declaration?.index !== undefined) {
            const offset = declaration.index + declaration[0].search(/\S/);
            const line = file.source.slice(0, offset).split("\n").length - 1;
            item.range = new Range(line, 0, line, 0);
          }
          const target = packages.find(candidate => uri.path.startsWith(candidate.folder.path + "/"))?.target;
          nextCases.set(id, { root, name: entry.name, item, target });
          file.item.children.add(item);
        }
      } catch (error) {
        // Keep the last known tests available when a syntax error prevents discovery.
        const known = controller.items.get(project.id);
        if (known) {
          projects[projects.length - 1] = known;
          for (const test of cases.values()) {
            if (test.root.toString() === project.id) nextCases.set(test.item.id, test);
          }
        }
        (known ?? project).error = String(error);
      }
    }
    for (const test of nextCases.values()) test.replay = cases.get(test.item.id)?.replay;
    cases.clear();
    for (const test of nextCases.values()) cases.set(test.item.id, test);
    controller.items.replace(projects);
    if (projects.some(project => project.tags.includes(nativeDebug))) {
      debugProfile ??= controller.createRunProfile("Debug Blood Test", TestRunProfileKind.Debug, runDebug, true, nativeDebug);
    } else {
      debugProfile?.dispose();
      debugProfile = undefined;
    }
  }

  async function runDebug(request: TestRunRequest, token: CancellationToken): Promise<void> {
    if (!workspace.isTrusted || token.isCancellationRequested) return;
    const selected = selectedCases(request, cases.values()).filter(test => test.item.tags.includes(nativeDebug));
    if (selected.length !== 1) {
      void window.showInformationMessage("Select one Blood test to debug.");
      return;
    }
    const [test] = selected;
    const seed = await window.showInputBox({
      title: "Debug Blood Test",
      prompt: "Enter a seed for a seeded test, or leave blank for a plain test.",
      validateInput: input => !input.trim() || testProfileArgs("seed", input) ? undefined : "Enter an unsigned 64-bit seed.",
    }, token);
    if (seed === undefined || token.isCancellationRequested) return;
    const run = controller.createTestRun(request);
    run.started(test.item);
    try {
      const result = await debugBloodTest(test.root, test.name, seed.trim() || undefined, token);
      if (token.isCancellationRequested) run.skipped(test.item);
      else if (!result.started) run.errored(test.item, new TestMessage("Blood could not start the debugger."));
      else if (result.exitCode === 0) run.passed(test.item);
      else if (result.exitCode !== undefined) run.failed(test.item, new TestMessage(`Test exited with status ${result.exitCode}.`));
      else run.skipped(test.item);
    } catch (error) {
      run.errored(test.item, new TestMessage(String(error)));
    } finally {
      run.end();
    }
  }

  function discover(): Promise<void> {
    return discovery ??= refresh().finally(() => { discovery = undefined; });
  }

  controller.resolveHandler = item => item ? undefined : discover();
  controller.refreshHandler = discover;

  async function runTests(request: TestRunRequest, cancellation: CancellationToken, options: RunOptions = {}): Promise<void> {
    const { replay, trace, args: profileArgs = [], continuous } = options;
    let run: TestRun | undefined;
    const abort = new AbortController();
    const listener = cancellation.onCancellationRequested(() => abort.abort());
    if (cancellation.isCancellationRequested) abort.abort();
    try {
      if (!workspace.isTrusted) return;
      if (!cases.size && !request.include) await discover();
      const paths = [...(continuous?.paths ?? [])];
      const selected = selectedCases(request, cases.values()).filter(test =>
        !paths.length || paths.some(path => path.startsWith(test.root.toString() + "/")));
      if (!selected.length) return;
      const groups = new Map<string, Case[]>();
      for (const test of selected) {
        const key = replay || trace ? test.item.id : test.root.toString();
        const group = groups.get(key) ?? [];
        group.push(test);
        groups.set(key, group);
      }
      if (continuous) {
        for (const [key, group] of groups) {
          const { root } = group[0];
          const compiler = bloodExecutable(root);
          if (!compiler) {
            continuous.snapshots.delete(key);
            continue;
          }
          const files = paths.filter(path => path.startsWith(key + "/"))
            .map(path => relative(root.fsPath, Uri.parse(path).fsPath).replaceAll("\\", "/"));
          const previous = continuous.snapshots.get(key);
          const selection = await continuousTestSelection(
            args => runBlood(compiler, args, root.fsPath, abort.signal), files, previous);
          if (abort.signal.aborted) return;
          if (selection.evaluated) continuous.snapshots.set(key, selection.evaluated);
          else continuous.snapshots.delete(key);
          if (selection.names !== undefined) {
            const names = new Set(selection.names);
            const affected = group.filter(test => names.has(test.name));
            if (affected.length) groups.set(key, affected);
            else groups.delete(key);
          }
        }
      }
      if (!groups.size) return;
      run = controller.createTestRun(request);
      for (const group of groups.values()) {
        for (const test of group) run.enqueued(test.item);
      }
      for (const group of groups.values()) {
        const { root } = group[0];
        if (abort.signal.aborted) {
          for (const test of group) run.skipped(test.item);
          continue;
        }
        const replayArgs = replay && replayTestArguments(group[0].replay, replay, trace);
        if (replay && !replayArgs) {
          const message = replay === "reduced"
            ? "Blood did not report a reduced input for this test.\r\n"
            : "Blood did not report a replay token for this test.\r\n";
          run.appendOutput(message, undefined, group[0].item);
          run.skipped(group[0].item);
          continue;
        }
        const compiler = bloodExecutable(root);
        if (!compiler) {
          for (const test of group) run.errored(test.item, new TestMessage("Blood compiler not found."));
          continue;
        }
        if (!request.continuous && !await saveBloodProject(root)) {
          for (const test of group) run.errored(test.item, new TestMessage("Save Blood sources before running tests."));
          continue;
        }
        for (const test of group) run.started(test.item);
        try {
          const selection = replayArgs || (trace ? [group[0].name] : testRunSelection(group));
          const args = [...(trace ? ["--trace"] : []), ...profileArgs, ...selection];
          const report = JSON.parse(await runBlood(compiler, ["test", "--json", ...args], root.fsPath, abort.signal)) as TestReport;
          if (!report.choices) throw new Error(report.message || "Blood did not return test results.");
          const choices = new Map(report.choices.map(choice => [choice.name, choice]));
          const exclusions = new Map(report.exclusions?.map(exclusion => [exclusion.name, exclusion.why]));
          const refusals = new Map(report.refusals?.map(refusal => [refusal.name, refusal.why]));
          for (const test of group) {
            const choice = choices.get(test.name);
            const reason = exclusions.get(test.name);
            if (!choice && reason) {
              run.appendOutput(reason + "\r\n", undefined, test.item);
              run.skipped(test.item);
            } else {
              const current = cases.get(test.item.id);
              if (!replay && current) current.replay = recordTestReplay(choice?.observation, choice?.engine, report);
              reportCase(run, test, choice ?? { name: test.name, refusal: refusals.get(test.name) ?? refusals.get("request") }, trace);
            }
          }
        } catch (error) {
          for (const test of group) {
            if (abort.signal.aborted) run.skipped(test.item);
            else run.errored(test.item, new TestMessage(String(error)));
          }
        }
      }
    } finally {
      listener.dispose();
      run?.end();
    }
  }

  async function runContinuously(request: TestRunRequest, token: CancellationToken): Promise<void> {
    if (!workspace.isTrusted || token.isCancellationRequested) return;
    const cancellation = new CancellationTokenSource();
    const stopOnCancellation = token.onCancellationRequested(() => cancellation.cancel());
    if (token.isCancellationRequested) cancellation.cancel();
    continuousSessions.add(cancellation);
    const snapshots = new Map<string, string>();
    const stamps = new Map<string, string>();
    const session = continuousTests(async (events, queued) => {
      let paths = events;
      try {
        if (events.size) {
          paths = await changedTestFiles(events, stamps, fileStamp);
          if (!paths.size) return;
        } else {
          const files = await bloodSourceFiles().then(uris => uris.map(uri => uri.toString()), () => []);
          await changedTestFiles(files, stamps, fileStamp);
        }
        await discover();
        if (!cancellation.token.isCancellationRequested) {
          await runTests(request, cancellation.token, { continuous: { paths, snapshots } });
        }
      } catch (error) {
        if (!cancellation.token.isCancellationRequested) void window.showErrorMessage(`Blood tests: ${String(error)}`);
      } finally {
        // The compiler may have read a queued save while inspecting this batch.
        if (paths.size && queued().size) {
          const newlyQueued = await changedTestFiles(
            [...queued()].filter(path => !paths.has(path)), stamps, fileStamp, false);
          for (const root of snapshots.keys()) {
            if ([...paths].some(path => path.startsWith(root + "/")) &&
              [...newlyQueued].some(path => path.startsWith(root + "/"))) snapshots.delete(root);
          }
        }
      }
    }, 300);
    function changed(uri: Uri): void {
      if (uri.scheme === "file" && workspace.getWorkspaceFolder(uri)) session.changed(uri.toString());
    }
    const changes = Disposable.from(
      watcher.onDidCreate(changed), watcher.onDidChange(changed), watcher.onDidDelete(changed),
      workspace.onDidSaveTextDocument(({ uri }) => { if (uri.path.endsWith(".blood")) changed(uri); }),
    );
    try {
      session.start();
      await new Promise<void>(resolve => {
        if (cancellation.token.isCancellationRequested) resolve();
        else cancellation.token.onCancellationRequested(resolve);
      });
    } finally {
      changes.dispose();
      stopOnCancellation.dispose();
      await session.stop();
      continuousSessions.delete(cancellation);
      cancellation.dispose();
    }
  }

  const reaching = commands.registerCommand("blood.runTestsThatReach", async () => {
    const editor = window.activeTextEditor;
    if (!workspace.isTrusted || !editor || editor.document.languageId !== "blood" ||
      editor.document.uri.scheme !== "file") return;
    const { document } = editor;
    await window.withProgress({ location: ProgressLocation.Notification, title: "Find Blood tests that reach this definition",
      cancellable: true }, async (_, token) => {
      const abort = new AbortController();
      const listener = token.onCancellationRequested(() => abort.abort());
      if (token.isCancellationRequested) abort.abort();
      try {
        const root = await bloodProject(document.uri);
        const compiler = root && bloodExecutable(root);
        if (!root || !compiler) throw new Error("Open a Blood project and configure the Blood compiler.");
        if (abort.signal.aborted) return;
        if (!await saveBloodProject(root)) throw new Error("Save Blood sources before finding reaching tests.");
        const source = document.getText();
        const version = document.version;
        const path = relative(root.fsPath, document.uri.fsPath).replaceAll("\\", "/");
        const ask = (args: string[]) => runBlood(compiler, args, root.fsPath, abort.signal);
        const target = await reachingTarget(ask, root.fsPath, path, source, document.offsetAt(editor.selection.active));
        if (document.isClosed || document.version !== version || abort.signal.aborted) return;
        if (!target) {
          void window.showInformationMessage("Place the cursor inside a Blood definition to find its reaching tests.");
          return;
        }
        const names = reachingTestNames(JSON.parse(await ask(["test", "--list", "--json", "--all-reaching", target])));
        if (!names.length) {
          void window.showInformationMessage(`No Blood tests reach ${target}.`);
          return;
        }
        await discovery;
        await discover();
        if (document.isClosed || document.version !== version || abort.signal.aborted) return;
        const items = names.map(name => cases.get(JSON.stringify([root.toString(), name]))?.item);
        if (!items.every((item): item is TestItem => item !== undefined)) {
          throw new Error("Blood listed reaching tests that could not be found in Test Explorer.");
        }
        await runTests(new TestRunRequest(items), token);
      } catch (error) {
        if (!abort.signal.aborted) void window.showErrorMessage(`Blood tests: ${String(error)}`);
      } finally {
        listener.dispose();
      }
    });
  });

  const copyReplay = commands.registerCommand("blood.copyReplayCommand", async (item: TestItem | undefined) => {
    if (!workspace.isTrusted) return;
    const replay = item && cases.get(item.id)?.replay;
    const original = replayTestCommand(replay, "original", process.platform);
    if (!original) {
      void window.showInformationMessage("Blood has no replay command for this test.");
      return;
    }
    const reduced = replayTestCommand(replay, "reduced", process.platform);
    const selected = reduced && reduced !== original
      ? (await window.showQuickPick([
        { label: "Original failing input", command: original },
        { label: "Smallest failing input", command: reduced },
      ], { placeHolder: "Choose which Blood replay command to copy" }))?.command
      : original;
    if (selected) {
      await env.clipboard.writeText(selected);
      window.setStatusBarMessage("Blood replay command copied.", 3000);
    }
  });

  const previews = new Map<string, string>();
  const snapshotProvider = workspace.registerTextDocumentContentProvider("blood-snapshot-preview", {
    provideTextDocumentContent: uri => previews.get(uri.toString()),
  });
  const updateSnapshot = commands.registerCommand("blood.updateExpectedText", async ({ test: item }: { test?: TestItem } = {}) => {
    const test = item && cases.get(item.id);
    if (!workspace.isTrusted || !test) return;
    const compiler = bloodExecutable(test.root);
    if (!compiler) {
      void window.showErrorMessage("Blood compiler not found.");
      return;
    }
    const cancellation = new CancellationTokenSource();
    const abort = new AbortController();
    const listener = cancellation.token.onCancellationRequested(() => abort.abort());
    let preview: Uri | undefined;
    try {
      const root = await realpath(test.root.fsPath);
      const change = await window.withProgress({
        location: ProgressLocation.Notification, title: "Preparing Blood snapshot update", cancellable: true,
      }, async (_progress, token) => {
        const cancel = token.onCancellationRequested(() => cancellation.cancel());
        if (token.isCancellationRequested) cancellation.cancel();
        try {
          return await previewTestSnapshot(root, test.name, (args, cwd) => runBlood(compiler, args, cwd, abort.signal));
        } finally {
          cancel.dispose();
        }
      });
      if (abort.signal.aborted) return;
      const file = join(root, change.path);
      const uri = Uri.file(join(test.root.fsPath, change.path));
      const document = await workspace.openTextDocument(uri);
      const ensureUnchanged = async () => {
        if (await realpath(file) !== file || await readFile(file, "utf8") !== change.before ||
            document.isDirty || document.getText() !== change.before) {
          throw new Error("The snapshot source changed. Save the file and preview the update again.");
        }
      };
      await ensureUnchanged();
      preview = uri.with({ scheme: "blood-snapshot-preview", query: randomUUID() });
      previews.set(preview.toString(), change.after);
      await commands.executeCommand("vscode.diff", uri, preview, `Update Expected Text (${basename(change.path)})`);
      const apply = "Apply Snapshot Update";
      if (await window.showInformationMessage("Apply the snapshot change shown in the diff?", apply) !== apply) return;
      await ensureUnchanged();
      const edit = new WorkspaceEdit();
      edit.replace(uri, new Range(document.positionAt(0), document.positionAt(change.before.length)), change.after);
      if (!await workspace.applyEdit(edit) || !await document.save()) throw new Error("Could not save the snapshot update.");
      await runTests(new TestRunRequest([test.item]), cancellation.token);
    } catch (error) {
      if (!abort.signal.aborted) void window.showErrorMessage(`Blood snapshot: ${String(error)}`);
    } finally {
      if (preview) previews.delete(preview.toString());
      listener.dispose();
      cancellation.dispose();
    }
  });

  controller.createRunProfile("Run Blood tests", TestRunProfileKind.Run, (request, token) =>
    request.continuous ? runContinuously(request, token) : runTests(request, token), true, undefined, true);
  controller.createRunProfile("Replay Blood failure", TestRunProfileKind.Run, (request, token) => runTests(request, token, { replay: "original" }));
  controller.createRunProfile("Replay Smallest Failing Input", TestRunProfileKind.Run, (request, token) =>
    runTests(request, token, { replay: "reduced" }));
  for (const { name, args } of fixedTestProfiles) {
    controller.createRunProfile(name, TestRunProfileKind.Run, (request, token) => runTests(request, token, { args }));
  }
  const profiles = [
    { name: "Run Blood tests with seed", kind: "seed", value: "0", prompt: "Enter a Blood seed (unsigned 64-bit integer)." },
    { name: "Run with More Seeds", kind: "seeds", value: "200",
      prompt: "Enter a positive seed count or START:COUNT (e.g. 42:200). The last seed must fit in an unsigned 64-bit integer." },
    { name: "Fuzz Blood tests", kind: "fuzz", value: "50", prompt: "Enter candidates per test or seconds, such as 30s." },
  ] as const;
  for (const { name, kind, value, prompt } of profiles) {
    controller.createRunProfile(name, TestRunProfileKind.Run, async (request, token) => {
      if (!workspace.isTrusted || token.isCancellationRequested) return;
      const input = await window.showInputBox({
        title: name, value, prompt,
        validateInput: input => testProfileArgs(kind, input) ? undefined : prompt,
      }, token);
      const args = input !== undefined && testProfileArgs(kind, input);
      if (args && !token.isCancellationRequested) await runTests(request, token, { args });
    });
  }
  controller.createRunProfile("Trace Blood test", TestRunProfileKind.Run, async (request, token) => {
    if (!workspace.isTrusted || token.isCancellationRequested) return;
    const seed = await window.showInputBox({
      title: "Trace Blood test",
      prompt: "Enter the seed for a seeded test. Leave blank for an unseeded test.",
      validateInput: input => !input.trim() || testProfileArgs("seed", input) ? undefined : "Enter an unsigned 64-bit seed.",
    }, token);
    if (seed === undefined || token.isCancellationRequested) return;
    const args = seed.trim() ? testProfileArgs("seed", seed) : [];
    if (args) await runTests(request, token, { trace: true, args });
  });
  controller.createRunProfile("Trace Blood failure", TestRunProfileKind.Run, (request, token) =>
    runTests(request, token, { replay: "original", trace: true }));
  let timer: ReturnType<typeof setTimeout> | undefined;
  const schedule = () => {
    // After the explorer has been opened, keep its view in sync with saved sources.
    if (!controller.items.size) return;
    clearTimeout(timer);
    timer = setTimeout(() => void discover().catch(error => window.showWarningMessage(String(error))), 350);
  };
  return Disposable.from(controller, reaching, copyReplay, snapshotProvider, updateSnapshot, watcher,
    watcher.onDidCreate(schedule), watcher.onDidChange(schedule),
    watcher.onDidDelete(schedule), workspace.onDidChangeWorkspaceFolders(schedule), { dispose: () => {
      clearTimeout(timer);
      for (const session of continuousSessions) session.cancel();
    } });
}
