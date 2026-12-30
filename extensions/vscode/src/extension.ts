import { ProgressLocation, Uri, commands, window, workspace, type ExtensionContext } from "vscode";
import { DidSaveTextDocumentNotification, HoverRequest, LanguageClient, Message, PublishDiagnosticsNotification, type LanguageClientOptions,
  type PublishDiagnosticsParams, type ServerOptions } from "vscode-languageclient/node";
import { compilerServer, findOnPath, installServer, releaseUrl, SERVER_VERSION, target } from "./server";

import { registerDebugging } from "./debug";
import { registerIndentation } from "./indentation";
import { registerLint } from "./lint";
import { registerManifestEditing } from "./manifestEditing";
import { isLengthDiagnostic } from "./lengthFix";
import { isMatchDiagnostic } from "./matchFix";
import { isFieldDiagnostic } from "./fieldFix";
import { PACKAGE_SOURCE_SCHEME, registerPackageSource } from "./packageSource";
import { registerTesting } from "./testing";
import { registerStandardLibrary, STANDARD_LIBRARY_SCHEME } from "./standardLibrary";
import { registerTasks } from "./tasks";
import { bloodProject, saveBloodProject } from "./toolchain";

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
  const compilerFixDiagnostics = new Map<string, PublishDiagnosticsParams>();
  const standardLibrary = registerStandardLibrary();
  const packages = registerPackageSource();
  context.subscriptions.push(standardLibrary.provider, packages.provider);
  const librarySchemes = new Set([STANDARD_LIBRARY_SCHEME, PACKAGE_SOURCE_SCHEME]);
  context.subscriptions.push(registerTesting(), registerLint(compilerFixDiagnostics), registerManifestEditing(),
    registerDebugging(), registerIndentation(), registerTasks(root => {
      // A package task can change the compiler's inputs without saving an editor buffer.
      const document = workspace.textDocuments.find(document => !document.isDirty && document.languageId === "blood" &&
        document.uri.scheme === "file" && document.uri.path.startsWith(root.path + "/"));
      if (document) {
        void client?.sendNotification(DidSaveTextDocumentNotification.type,
          { textDocument: { uri: document.uri.toString() } }).catch(() => {});
      }
    }),
    commands.registerCommand("blood.saveProject", async () => {
      const active = window.activeTextEditor?.document;
      const root = active && await bloodProject(active.uri);
      if (!root) return;
      if (!await saveBloodProject(root)) void window.showWarningMessage("Some Blood files could not be saved.");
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
    middleware: {
      async didOpen(document, next) {
        if (!librarySchemes.has(document.uri.scheme)) await next(document);
      },
      async didClose(document, next) {
        if (!librarySchemes.has(document.uri.scheme)) await next(document);
      },
      async provideDefinition(document, position, token, next) {
        const result = await next(document, position, token);
        if (result && (!Array.isArray(result) || result.length)) return packages.readonlyDefinitions(result);
        return await standardLibrary.definition(document, position, token, async symbol => {
          const runningClient = client;
          if (!runningClient) return false;
          const params = runningClient.code2ProtocolConverter.asTextDocumentPositionParams(document, position);
          const hover = await runningClient.sendRequest(HoverRequest.type, params, token).catch(() => null);
          const contents = hover?.contents;
          if (!contents || typeof contents !== "object" || !("kind" in contents) || contents.kind !== "markdown") return false;
          return contents.value.split("```")[1]?.match(/[A-Za-z_]\w*(?:\.[A-Za-z_]\w*)+/g)?.includes(symbol) ?? false;
        }) ?? result;
      },
    },
    connectionOptions: {
      messageStrategy: {
        handleMessage(message, next) {
          // The language client drops the LSP notification's document version
          // when it converts published diagnostics to editor diagnostics.
          if (Message.isNotification(message) && message.method === PublishDiagnosticsNotification.method) {
            const params = message.params as PublishDiagnosticsParams;
            const uri = Uri.parse(params.uri).toString();
            const diagnostics = params.diagnostics.filter(diagnostic =>
              isLengthDiagnostic(diagnostic) || isMatchDiagnostic(diagnostic) || isFieldDiagnostic(diagnostic));
            if (params.version !== undefined && diagnostics.length) {
              compilerFixDiagnostics.set(uri, { ...params, diagnostics });
            } else {
              compilerFixDiagnostics.delete(uri);
            }
          }
          return next(message);
        },
      },
    },
  };
  client = new LanguageClient("blood", "Blood Language Server", serverOptions, clientOptions);
  context.subscriptions.push(client);
  await client.start();
}

export async function deactivate(): Promise<void> {
  await client?.stop();
}
