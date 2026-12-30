import { basename, relative } from "node:path";
import { CancellationToken, CodeAction, CodeActionKind, CodeActionTriggerKind, Disposable, ProcessExecution,
  Task, TaskDefinition, TaskGroup, Uri, commands, languages, tasks, window, workspace } from "vscode";
import { dependencyRepairFromCheck, dependencyRepairFromDiagnostic, dependencyRepairLabels,
  isDependencyRepair } from "./dependencyRepair";
import { bloodExecutable, bloodProject, projectRoots, runBlood } from "./toolchain";

const ACTIONS = ["check", "build", "run", "test", "lint", "pkg-fetch", "pkg-lock"] as const;
type Action = typeof ACTIONS[number];
const REPAIR_COMMAND = "blood.repairDependencies";
const dependencyFiles = new Set(["package.blood", "workspace.blood", "package.lock"]);

function projectPath(root: Uri): string {
  const folder = workspace.getWorkspaceFolder(root);
  return folder ? relative(folder.uri.fsPath, root.fsPath).replaceAll("\\", "/") || "." : ".";
}

function bloodTask(root: Uri, action: Action,
  definition: TaskDefinition = { type: "blood", action, project: projectPath(root) }): Task | undefined {
  const folder = workspace.getWorkspaceFolder(root);
  const compiler = bloodExecutable(root);
  if (!folder || !compiler) return;
  const project = projectPath(root);
  const command = action === "pkg-fetch" ? ["pkg", "fetch"] : action === "pkg-lock" ? ["pkg", "lock"] : [action];
  const label = isDependencyRepair(action) ? dependencyRepairLabels[action] : action;
  const name = project === "." ? label : `${label} (${project})`;
  const task = new Task(definition, folder, name, "Blood", new ProcessExecution(compiler, command, { cwd: root.fsPath }));
  if (action === "build") task.group = TaskGroup.Build;
  if (action === "test") task.group = TaskGroup.Test;
  return task;
}

function hasUnsavedDependencyFiles(root: Uri): boolean {
  return workspace.textDocuments.some(document => document.isDirty && document.uri.scheme === "file" &&
    document.uri.path.startsWith(root.path + "/") && dependencyFiles.has(basename(document.uri.path)));
}

async function checkDependencyRepair(root: Uri, token: CancellationToken) {
  const compiler = bloodExecutable(root);
  if (!compiler || token.isCancellationRequested) return;
  const abort = new AbortController();
  const listener = token.onCancellationRequested(() => abort.abort());
  try {
    const output = await runBlood(compiler, ["--frozen", "check", "--json"], root.fsPath,
      AbortSignal.any([abort.signal, AbortSignal.timeout(5000)]));
    return dependencyRepairFromCheck(JSON.parse(output));
  } catch {
    return undefined;
  } finally {
    listener.dispose();
  }
}

export function registerTasks(dependenciesRepaired: (root: Uri) => void): Disposable {
  return Disposable.from(
    tasks.registerTaskProvider("blood", {
      async provideTasks() {
        if (!workspace.isTrusted) return [];
        return (await projectRoots()).flatMap(root => ACTIONS.flatMap(action => {
          const task = bloodTask(root, action);
          return task ? [task] : [];
        }));
      },
      async resolveTask(task) {
        if (!workspace.isTrusted || typeof task.scope !== "object") return;
        const action = ACTIONS.find(action => action === task.definition.action);
        if (!action) return;
        const scope = task.scope.uri.toString();
        const root = (await projectRoots()).find(root =>
          workspace.getWorkspaceFolder(root)?.uri.toString() === scope &&
          projectPath(root) === (task.definition.project ?? "."));
        return root && bloodTask(root, action, task.definition);
      },
    }),
    languages.registerCodeActionsProvider([{ scheme: "file", pattern: "**/{package.blood,workspace.blood,package.lock}" }], {
      async provideCodeActions(document, _range, context, token) {
        if (!workspace.isTrusted || token.isCancellationRequested) return;
        const root = await bloodProject(document.uri);
        if (!root || token.isCancellationRequested || hasUnsavedDependencyFiles(root)) return;
        const lock = Uri.joinPath(root, "package.lock");
        const diagnostics = [...context.diagnostics, ...languages.getDiagnostics(lock)];
        // Older Blood versions only log manifest failures. An explicit request can inspect
        // the saved project with a frozen check, which cannot fetch or rewrite dependencies.
        const repair = context.triggerKind === CodeActionTriggerKind.Invoke
          ? await checkDependencyRepair(root, token)
          : diagnostics.map(dependencyRepairFromDiagnostic).find(action => action !== undefined);
        if (!repair || token.isCancellationRequested) return;
        const title = dependencyRepairLabels[repair];
        const fix = new CodeAction(title, CodeActionKind.QuickFix);
        fix.diagnostics = context.diagnostics.filter(diagnostic => dependencyRepairFromDiagnostic(diagnostic) === repair);
        fix.command = { title, command: REPAIR_COMMAND, arguments: [document.uri, repair] };
        return [fix];
      },
    }, { providedCodeActionKinds: [CodeActionKind.QuickFix] }),
    commands.registerCommand(REPAIR_COMMAND, async (resource: Uri, action: unknown) => {
      if (!workspace.isTrusted || resource?.scheme !== "file" || !isDependencyRepair(action)) return;
      const root = await bloodProject(resource);
      if (!root) return;
      if (hasUnsavedDependencyFiles(root)) {
        void window.showWarningMessage("Save the Blood manifests and lockfile before repairing dependencies.");
        return;
      }
      const task = bloodTask(root, action);
      if (!task) {
        void window.showErrorMessage("Install Blood or set blood.compiler.path.");
        return;
      }
      await tasks.executeTask(task);
    }),
    tasks.onDidEndTaskProcess(({ execution, exitCode }) => {
      const { definition, execution: process } = execution.task;
      if (exitCode === 0 && definition.type === "blood" && isDependencyRepair(definition.action) &&
        process instanceof ProcessExecution && process.options?.cwd) {
        dependenciesRepaired(Uri.file(process.options.cwd));
      }
    }),
    commands.registerCommand("blood.runProject", async () => {
      if (!workspace.isTrusted) return;
      const document = window.activeTextEditor?.document;
      const root = document && await bloodProject(document.uri);
      if (!root) {
        void window.showErrorMessage("Open a runnable Blood project first.");
        return;
      }
      const task = bloodTask(root, "run");
      if (!task) {
        void window.showErrorMessage("Install Blood or set blood.compiler.path.");
        return;
      }
      if (await workspace.saveAll()) await tasks.executeTask(task);
    }),
  );
}
