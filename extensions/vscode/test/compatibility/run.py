"""Run the packaged Blood extension against an extracted upstream compiler."""

import argparse
import json
import os
from pathlib import Path
from queue import Queue
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread

HERE = Path(__file__).resolve().parent
EDITING_METHODS = {
    "textDocument/definition": "definitionProvider",
    "textDocument/hover": "hoverProvider",
    "textDocument/completion": "completionProvider",
    "textDocument/references": "referencesProvider",
    "textDocument/documentHighlight": "documentHighlightProvider",
    "textDocument/semanticTokens/full": "semanticTokensProvider",
    "textDocument/documentSymbol": "documentSymbolProvider",
    "workspace/symbol": "workspaceSymbolProvider",
    "textDocument/foldingRange": "foldingRangeProvider",
    "textDocument/inlayHint": "inlayHintProvider",
    "textDocument/signatureHelp": "signatureHelpProvider",
    "textDocument/typeDefinition": "typeDefinitionProvider",
    "textDocument/implementation": "implementationProvider",
    "textDocument/prepareRename": "renameProvider",
    "textDocument/rename": "renameProvider",
}


class LanguageServer:
    def __init__(self, process):
        self.process = process
        self.incoming = Queue()
        self.next_id = 0
        Thread(target=self.read_messages, daemon=True).start()

    def read_messages(self):
        try:
            stream = self.process.stdout
            while header := stream.readline():
                headers = {}
                while header.strip():
                    name, value = header.decode("ascii").split(":", 1)
                    headers[name.lower()] = value.strip()
                    header = stream.readline()
                size = int(headers["content-length"])
                self.incoming.put(json.loads(stream.read(size)))
        except Exception as error:
            self.incoming.put(error)
        finally:
            self.incoming.put(EOFError("LSP server closed stdout"))

    def send(self, method, params=None, request_id=None):
        message = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            message["params"] = params
        if request_id is not None:
            message["id"] = request_id
        body = json.dumps(message).encode("utf-8")
        self.process.stdin.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
        self.process.stdin.flush()

    def request(self, method, params=None):
        self.next_id += 1
        self.send(method, params, self.next_id)
        while True:
            reply = self.incoming.get(timeout=20)
            if isinstance(reply, Exception):
                raise reply
            if reply.get("id") == self.next_id:
                return reply


def copy_project(root, label):
    return shutil.copytree(HERE / "project", root / label)


def position(source, needle, inside=0):
    offset = source.index(needle) + inside
    before = source[:offset]
    return {"line": before.count("\n"), "character": len(before.rsplit("\n", 1)[-1])}


def has_result(method, result):
    if method == "textDocument/completion" and isinstance(result, dict):
        result = result.get("items")
    if method == "textDocument/semanticTokens/full" and isinstance(result, dict):
        result = result.get("data")
    if method == "textDocument/rename" and isinstance(result, dict):
        result = result.get("documentChanges") or result.get("changes")
    return bool(result)


def rename_texts(result):
    if changes := result.get("changes"):
        return [edit["newText"] for edits in changes.values() for edit in edits]
    return [edit["newText"] for change in result.get("documentChanges", []) for edit in change["edits"]]


def probe_server(command, project, environment, standalone):
    with subprocess.Popen(
        command, cwd=project, env=environment, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    ) as process:
        try:
            server = LanguageServer(process)
            root_uri = project.as_uri()
            initialized = server.request("initialize", {
                "rootUri": root_uri,
                "workspaceFolders": [{"uri": root_uri, "name": "compat"}],
                "capabilities": {"general": {"positionEncodings": ["utf-16"]}},
            })
            capabilities = initialized["result"]["capabilities"]
            server.send("initialized", {})
            main = project / "main.blood"
            answer = project / "answer.blood"
            main_uri = main.as_uri()
            answer_uri = answer.as_uri()
            source = main.read_text()
            answer_source = answer.read_text()
            for uri, text in ((main_uri, source), (answer_uri, answer_source)):
                server.send("textDocument/didOpen", {
                    "textDocument": {"uri": uri, "languageId": "blood", "version": 1, "text": text},
                })
            call = position(source, "answer()", 2)
            signature = position(source, "answer()", len("answer("))
            inferred = position(source, "config.value", 2)
            trait = position(answer_source, "Describe", 2)
            rename = position(answer_source, "value: i32", 2)
            end = {"line": len(source.splitlines()), "character": 0}
            probes = {
                "textDocument/definition": {"textDocument": {"uri": main_uri}, "position": call},
                "textDocument/hover": {"textDocument": {"uri": main_uri}, "position": call},
                "textDocument/completion": {"textDocument": {"uri": main_uri}, "position": call},
                "textDocument/references": {"textDocument": {"uri": main_uri}, "position": call,
                    "context": {"includeDeclaration": True}},
                "textDocument/documentHighlight": {"textDocument": {"uri": main_uri}, "position": call},
                "textDocument/semanticTokens/full": {"textDocument": {"uri": main_uri}},
                "textDocument/documentSymbol": {"textDocument": {"uri": main_uri}},
                "workspace/symbol": {"query": "Config"},
                "textDocument/foldingRange": {"textDocument": {"uri": main_uri}},
                "textDocument/inlayHint": {"textDocument": {"uri": main_uri},
                    "range": {"start": {"line": 0, "character": 0}, "end": end}},
                "textDocument/signatureHelp": {"textDocument": {"uri": main_uri}, "position": signature},
                "textDocument/typeDefinition": {"textDocument": {"uri": main_uri}, "position": inferred},
                "textDocument/implementation": {"textDocument": {"uri": answer_uri}, "position": trait},
                "textDocument/prepareRename": {"textDocument": {"uri": answer_uri}, "position": rename},
                "textDocument/rename": {"textDocument": {"uri": answer_uri}, "position": rename,
                    "newName": "amount"},
            }
            support = {}
            for method, capability in EDITING_METHODS.items():
                reply = server.request(method, probes[method])
                advertised = bool(capabilities.get(capability))
                if "error" in reply:
                    if standalone or advertised or reply["error"]["code"] != -32601:
                        raise AssertionError(f"{method}: {reply['error']}")
                    support[method] = "Unavailable"
                    continue
                result = reply["result"]
                if standalone and (not advertised or not has_result(method, result)):
                    raise AssertionError(f"{method}: expected an advertised capability and results")
                if standalone and method == "textDocument/rename" and rename_texts(result).count("amount: value") != 2:
                    raise AssertionError("field rename should expand both the shorthand initializer and pattern")
                support[method] = "Supported" if advertised else "Responds without advertising"
            if standalone:
                dot_call = "config.describe()"
                completion = server.request("textDocument/completion", {
                    "textDocument": {"uri": answer_uri},
                    "position": position(answer_source, dot_call, len("config.")),
                })["result"]
                items = completion.get("items", []) if isinstance(completion, dict) else completion
                method = next((item for item in items or [] if item["label"] == "describe"), {})
                if (method.get("kind") != 2 or method.get("detail") != "describe() -> str"
                        or method.get("labelDetails") != {"detail": "() -> str", "description": "compat.Describe"}
                        or method.get("documentation") != "Returns a description of the value."):
                    raise AssertionError(f"trait completion should include its call signature, trait, and docs: {method}")
                targets = server.request("textDocument/definition", {
                    "textDocument": {"uri": answer_uri},
                    "position": position(answer_source, dot_call, len("config.d")),
                })["result"]
                impl_position = position(answer_source, "fn describe(value: Config)", len("fn "))
                if isinstance(targets, dict):
                    targets = [targets]
                if not any(location["uri"] == answer_uri and location["range"]["start"] == impl_position
                           for location in targets or []):
                    raise AssertionError(f"trait dot call should navigate to the concrete implementation: {targets}")
                completion = server.request("textDocument/completion", {
                    "textDocument": {"uri": answer_uri},
                    "position": position(answer_source, "holder.value.number", len("holder.")),
                })["result"]
                items = completion.get("items", []) if isinstance(completion, dict) else completion
                if not any(item["label"] == "value" and item.get("detail") == "NestedItem" for item in items):
                    raise AssertionError("generic field completion should show its substituted type")
                target = server.request("textDocument/typeDefinition", {
                    "textDocument": {"uri": answer_uri},
                    "position": position(answer_source, "holder.value.number", len("holder.v")),
                })["result"]
                if not any(location["uri"] == answer_uri and location["range"]["start"] ==
                           position(answer_source, "struct NestedItem", len("struct ")) for location in target or []):
                    raise AssertionError("generic field type definition should resolve to NestedItem")
                variant_rename = server.request("textDocument/rename", {
                    "textDocument": {"uri": answer_uri},
                    "position": position(answer_source, "payload: 2"),
                    "newName": "score",
                })
                if "error" in variant_rename:
                    raise AssertionError(f"enum payload rename: {variant_rename['error']}")
                expected = ["score", "score", "score", "score: payload", "score: payload"]
                if sorted(rename_texts(variant_rename["result"])) != expected:
                    raise AssertionError("enum payload rename did not preserve the other variant and local bindings")
            server.request("shutdown")
            server.send("exit")
            if process.wait(timeout=10):
                raise RuntimeError(f"Language server exited with code {process.returncode}")
            return support
        finally:
            if process.poll() is None:
                process.kill()


def test_editor(args, root, extension, mode, environment):
    project = copy_project(root, f"editor-{mode}")
    dependency = root / f"dependency-{mode}"
    dependency.mkdir()
    (dependency / "package.blood").write_text('Package { name: "fixturedep", version: "0.1.0" }\n')
    (dependency / "lib.blood").write_text("namespace fixturedep;\npub fn fixture_value() -> u64 { 7u64 }\n")
    subprocess.run(["git", "init", "--quiet", "--template="], cwd=dependency, check=True)
    subprocess.run(["git", "add", "package.blood", "lib.blood"], cwd=dependency, check=True)
    subprocess.run(["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                    "-c", "commit.gpgsign=false", "commit", "--quiet", "-m", "Fixture"],
                   cwd=dependency, check=True)
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=dependency, text=True).strip()
    environment = {**environment, "BLOOD_PKG_CACHE": str(root / f"package-cache-{mode}"),
                   "BLOOD_PKG_ALLOW_LOCAL": "1"}
    subprocess.run([args.blood, "pkg", "add", dependency.as_uri(), "--name", "fixturedep", "--rev", revision],
                   cwd=project, env=environment, check=True, stdout=subprocess.DEVNULL, timeout=30)
    settings = project / ".vscode"
    settings.mkdir()
    (settings / "settings.json").write_text(json.dumps({
        "blood.server.backend": mode,
        "blood.server.path": str(args.blood if mode == "compiler" else args.server),
        "editor.autoIndent": "full",
        "files.autoSave": "off",
    }))
    result = root / f"{mode}-editor-result.txt"
    completed = subprocess.run([
        args.code,
        str(project),
        f"--user-data-dir={root / f'profile-{mode}'}",
        f"--extensions-dir={root / f'extensions-{mode}'}",
        f"--extensionDevelopmentPath={extension}",
        f"--extensionTestsPath={HERE / 'editor.cjs'}",
        "--disable-workspace-trust",
        "--skip-welcome",
        "--skip-release-notes",
    ], env={**environment, "BLOOD_COMPAT_EDITOR_RESULT": str(result)},
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=120)
    if completed.returncode or not result.is_file():
        print(completed.stdout, flush=True)
        raise AssertionError(f"VS Code {mode} smoke test failed (exit code {completed.returncode})")
    return result.read_text().strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("blood", "server"):
        parser.add_argument(f"--{name}", required=True, type=Path)
    for name in ("code", "vsix"):
        parser.add_argument(f"--{name}", type=Path)
    parser.add_argument("--protocol-only", action="store_true",
                        help="run the compiler and LSP matrix without launching VS Code")
    args = parser.parse_args()
    if not args.protocol_only and (args.code is None or args.vsix is None):
        parser.error("--code and --vsix are required unless --protocol-only is set")
    paths = ("blood", "server") if args.protocol_only else ("blood", "server", "code", "vsix")
    for name in paths:
        setattr(args, name, getattr(args, name).resolve(strict=True))

    # VS Code appends a Unix socket name to its profile dir. macOS's default
    # TMPDIR can make the resulting path exceed the socket length limit.
    temp_parent = "/tmp" if sys.platform == "darwin" and not args.protocol_only else None
    with TemporaryDirectory(prefix="blood-compat-", dir=temp_parent) as temp:
        root = Path(temp).resolve()
        environment = {
            **os.environ,
            "BLOOD_CACHE_DIR": str(root / "cache"),
            "BLOOD_COMPILER": str(args.blood),
            "BLOOD_TOOLCHAIN": "local",
        }
        version = subprocess.check_output([args.blood, "--version"], env=environment, text=True).strip()
        print(version, flush=True)
        project = copy_project(root, "protocol")
        subprocess.run([args.blood, "check"], cwd=project, env=environment, check=True, timeout=60)
        upstream = probe_server([args.blood, "lsp"], project, environment, standalone=False)
        standalone = probe_server([args.server], project, environment, standalone=True)

        table = [
            "| LSP request | Anomaly | Standalone |",
            "| --- | --- | --- |",
            *(f"| `{method}` | {upstream[method]} | {standalone[method]} |" for method in EDITING_METHODS),
        ]
        print("\n".join(table), flush=True)

        editor_results = []
        if not args.protocol_only:
            unpacked = root / "vsix"
            shutil.unpack_archive(args.vsix, unpacked, format="zip")
            for mode in ("compiler", "standalone"):
                result = test_editor(args, root, unpacked / "extension", mode, environment)
                print(result, flush=True)
                editor_results.append(f"- {result}")
        if summary_path := os.environ.get("GITHUB_STEP_SUMMARY"):
            with Path(summary_path).open("a") as summary:
                summary.write("\n".join([f"## {version}", "", *table, "", *editor_results, ""]))


if __name__ == "__main__":
    main()
