import { isAbsolute, normalize } from "node:path";
import { testProfileArgs } from "./testProfileArgs";

export function supportsTestExport(help: string): boolean {
  return /(?:^|[\s[])--emit-exe(?=[\s=]|$)/m.test(help);
}

export function testExportArguments(program: string, name: string, seed?: string): string[] {
  const seedArgs = seed === undefined ? [] : testProfileArgs("seed", seed);
  if (!seedArgs) throw new Error("Enter an unsigned 64-bit seed.");
  return ["test", "--json", "--emit-exe", program, ...seedArgs, name];
}

export function parseTestExecutable(output: string, program: string, name: string): { cwd: string; args: string[] } {
  const report = JSON.parse(output);
  if (!report?.ok) {
    const refusal = Array.isArray(report?.refusals)
      ? report.refusals.find((item: { why?: unknown }) => typeof item?.why === "string")?.why
      : undefined;
    throw new Error(refusal || report?.message || "Blood could not export the selected test.");
  }
  if (report.name !== name || typeof report.program !== "string" || normalize(report.program) !== normalize(program) ||
    typeof report.cwd !== "string" || !isAbsolute(report.cwd) ||
    !Array.isArray(report.args) || !report.args.every((arg: unknown) => typeof arg === "string")) {
    throw new Error("Blood returned invalid test launch information.");
  }
  return { cwd: report.cwd, args: report.args };
}
