export interface TestEntry {
  name: string;
  file: string;
}

export function testRunSelection(tests: readonly { name: string; target?: string }[]): string[] {
  const targets = tests.map(test => test.target);
  const scoped = targets.every((target): target is string => target !== undefined) ? [...new Set(targets)] : [];
  return [...scoped, "--exact", ...tests.flatMap(test => ["-k", test.name])];
}

export function scopedTestEntries(output: string): TestEntry[] | undefined {
  const report = JSON.parse(output) as { ok?: boolean; choices?: { name?: string; path?: string }[] } | null;
  if (report?.ok !== true || !Array.isArray(report.choices)) return;
  return report.choices.flatMap(choice => typeof choice?.name === "string" && typeof choice.path === "string"
    ? [{ name: choice.name, file: choice.path }] : []);
}
