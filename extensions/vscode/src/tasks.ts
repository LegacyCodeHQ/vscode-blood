import { relative } from "node:path";
import { Disposable, ProcessExecution, Task, TaskDefinition, TaskGroup, Uri, commands, tasks, window, workspace } from "vscode";
import { bloodExecutable, bloodProject, projectRoots } from "./toolchain";

const ACTIONS = ["check", "build", "run", "test", "lint", "pkg-fetch", "pkg-lock"] as const;
type Action = typeof ACTIONS[number];

function projectPath(root: Uri): string {
  const folder = workspace.getWorkspaceFolder(root);
  return folder ? relative(folder.uri.fsPath, root.fsPath).replaceAll("\\", "/") || "." : ".";
}

function bloodTask(root: Uri, action: Action, definition: TaskDefinition): Task | undefined {
  const folder = workspace.getWorkspaceFolder(root);
  const compiler = bloodExecutable(root);
  if (!folder || !compiler) return;
  const project = projectPath(root);
  const command = action === "pkg-fetch" ? ["pkg", "fetch"] : action === "pkg-lock" ? ["pkg", "lock"] : [action];
  const label = action === "pkg-fetch" ? "Fetch dependencies" : action === "pkg-lock" ? "Refresh dependency lock" : action;
  const name = project === "." ? label : `${label} (${project})`;
  const task = new Task(definition, folder, name, "Blood", new ProcessExecution(compiler, command, { cwd: root.fsPath }));
  if (action === "build") task.group = TaskGroup.Build;
  if (action === "test") task.group = TaskGroup.Test;
  return task;
}

export function registerTasks(): Disposable {
  return Disposable.from(
    tasks.registerTaskProvider("blood", {
      async provideTasks() {
        if (!workspace.isTrusted) return [];
        return (await projectRoots()).flatMap(root => ACTIONS.flatMap(action => {
          const task = bloodTask(root, action, { type: "blood", action, project: projectPath(root) });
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
    commands.registerCommand("blood.runProject", async () => {
      if (!workspace.isTrusted) return;
      const document = window.activeTextEditor?.document;
      const root = document && await bloodProject(document.uri);
      if (!root) {
        void window.showErrorMessage("Open a runnable Blood project first.");
        return;
      }
      const task = bloodTask(root, "run", { type: "blood", action: "run", project: projectPath(root) });
      if (!task) {
        void window.showErrorMessage("Install Blood or set blood.compiler.path.");
        return;
      }
      if (await workspace.saveAll()) await tasks.executeTask(task);
    }),
  );
}
