import { ProgressLocation, commands, window, workspace, type ExtensionContext } from "vscode";
import { LanguageClient, type LanguageClientOptions, type ServerOptions } from "vscode-languageclient/node";
import { compilerServer, findOnPath, installServer, releaseUrl, SERVER_VERSION, target } from "./server";

import { registerDebugging } from "./debug";
import { registerLint } from "./lint";
import { registerTesting } from "./testing";
import { registerTasks } from "./tasks";
import { bloodProject } from "./toolchain";

let client: LanguageClient | undefined;

async function standaloneCommand(context: ExtensionContext, configured: string | undefined): Promise<string> {
  if (configured) return configured;
  const onPath = findOnPath(process.env.PATH, process.platform);
  if (onPath) return onPath;

  const platform = target(process.platform, process.arch);
  if (!platform) {
    throw new Error(`blood-language-server has no release for ${process.platform}-${process.arch}; `
      + "install it with `cargo install blood-language-server` or set blood.server.path");
  }
  return window.withProgress(
    { location: ProgressLocation.Notification, title: `Downloading blood-language-server ${SERVER_VERSION}` },
    () => installServer(context.globalStorageUri.fsPath, SERVER_VERSION, releaseUrl(SERVER_VERSION, platform), process.platform),
  );
}

export async function activate(context: ExtensionContext): Promise<void> {
  context.subscriptions.push(registerTesting(), registerLint(), registerDebugging(), registerTasks(),
    commands.registerCommand("blood.saveProject", async () => {
      const active = window.activeTextEditor?.document;
      const root = active && await bloodProject(active.uri);
      if (!root) return;
      const results = await Promise.all(workspace.textDocuments.filter(document => document.isDirty &&
        document.languageId === "blood" && document.uri.scheme === "file" &&
        document.uri.path.startsWith(root.path + "/")).map(document => document.save()));
      if (results.includes(false)) void window.showWarningMessage("Some Blood files could not be saved.");
    }));
  const settings = workspace.getConfiguration("blood");
  const configured = settings.get<string>("server.path");
  const compilerPath = settings.get<string>("compiler.path");
  let serverOptions: ServerOptions;
  try {
    serverOptions = settings.get("server.backend") === "compiler"
      ? compilerServer(configured || compilerPath || process.env.BLOOD_COMPILER, process.env.PATH, process.platform)
      : {
        command: await standaloneCommand(context, configured),
        options: compilerPath ? { env: { ...process.env, BLOOD_COMPILER: compilerPath } } : undefined,
      };
  } catch (error) {
    window.showErrorMessage(`Blood: ${error instanceof Error ? error.message : error}`);
    return;
  }
  const clientOptions: LanguageClientOptions = {
    documentSelector: [{ language: "blood" }],
  };
  client = new LanguageClient("blood", "Blood Language Server", serverOptions, clientOptions);
  context.subscriptions.push(client);
  await client.start();
}

export async function deactivate(): Promise<void> {
  await client?.stop();
}
