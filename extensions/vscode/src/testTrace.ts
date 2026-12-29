export interface TestTrace {
  frames?: { symbol: string; locals?: { name: string; value: string }[] }[];
  history?: { step: number; kind: string | Record<string, unknown>; symbol: string }[];
}

export function formatTestTrace(trace: TestTrace | undefined): string | undefined {
  const lines: string[] = [];
  if (trace?.frames?.length) {
    lines.push("Blood VM stack");
    for (const frame of trace.frames) {
      lines.push("  " + frame.symbol);
      for (const local of frame.locals ?? []) lines.push(`    ${local.name} = ${local.value}`);
    }
  }
  if (trace?.history?.length) {
    lines.push("Blood VM events");
    for (const event of trace.history) {
      const kind = typeof event.kind === "string" ? event.kind : JSON.stringify(event.kind);
      lines.push(`  ${event.step} ${kind} ${event.symbol}`);
    }
  }
  return lines.length ? lines.join("\n") : undefined;
}
