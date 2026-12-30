export const CODELLDB_EXTENSION = "vadimcn.vscode-lldb";
export const CODELLDB_TYPE = "lldb";

export type BloodDebugAdapter = { kind: "lldb-dap"; path: string } | { kind: "codelldb" };

export function debugAdapterConfiguration(adapter: BloodDebugAdapter, root: string, canonicalRoot: string) {
  const sourceMap = canonicalRoot === root ? [[".", root]] : [[canonicalRoot, root], [".", root]];
  if (adapter.kind === "codelldb") {
    return { type: CODELLDB_TYPE, sourceMap: Object.fromEntries(sourceMap) };
  }
  return { __bloodAdapter: adapter.path, sourceMap };
}
