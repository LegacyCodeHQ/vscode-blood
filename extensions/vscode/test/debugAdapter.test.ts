import { describe, expect, test } from "bun:test";
import { debugAdapterConfiguration } from "../src/debugAdapter";

describe("Blood debugger launch configuration", () => {
  test("uses lldb-dap's list of source mappings for a symlinked package", () => {
    expect(debugAdapterConfiguration({ kind: "lldb-dap", path: "/usr/bin/lldb-dap" },
      "/home/me/link", "/home/me/project")).toEqual({
      __bloodAdapter: "/usr/bin/lldb-dap",
      sourceMap: [["/home/me/project", "/home/me/link"], [".", "/home/me/link"]],
    });
  });

  test("delegates to CodeLLDB with an object of source mappings", () => {
    expect(debugAdapterConfiguration({ kind: "codelldb" }, "/home/me/link", "/home/me/project")).toEqual({
      type: "lldb",
      sourceMap: { "/home/me/project": "/home/me/link", ".": "/home/me/link" },
    });
  });

  test("maps relative source paths in an ordinary CodeLLDB package", () => {
    expect(debugAdapterConfiguration({ kind: "codelldb" }, "/home/me/project", "/home/me/project")).toEqual({
      type: "lldb",
      sourceMap: { ".": "/home/me/project" },
    });
  });
});
