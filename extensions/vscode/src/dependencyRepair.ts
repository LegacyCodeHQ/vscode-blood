import type { DiagnosticText } from "./compilerFix";

export const dependencyRepairLabels = {
  "pkg-fetch": "Fetch dependencies",
  "pkg-lock": "Refresh dependency lock",
} as const;

export type DependencyRepair = keyof typeof dependencyRepairLabels;

export function isDependencyRepair(action: unknown): action is DependencyRepair {
  return action === "pkg-fetch" || action === "pkg-lock";
}

function repairForMessage(message: unknown): DependencyRepair | undefined {
  if (typeof message !== "string" || !message.startsWith("package.lock: ")) return;
  const detail = message.slice("package.lock: ".length).trim();
  if (detail.endsWith("; run blood pkg fetch") &&
    /\b(?:is not cached|missing or invalid (?:package provenance|workspace|release tag) receipt)\b/.test(detail)) {
    return "pkg-fetch";
  }
  if (/^external dependency '[^'\r\n]+'[^\r\n]* needs blood pkg lock$/.test(detail) ||
    /^`[^`\r\n]+` exceeds its package\.blood edge: the (?:commit pin|rev pin|ref pin|hash pin|url|path|version floor|dep has no locked entry)$/.test(detail)) {
    return "pkg-lock";
  }
}

export function dependencyRepairFromDiagnostic(diagnostic: DiagnosticText): DependencyRepair | undefined {
  const prefix = "rejected manifest_refused: ";
  if (diagnostic.source === "blood" && diagnostic.code === "manifest_refused" &&
    typeof diagnostic.message === "string" && diagnostic.message.startsWith(prefix)) {
    return repairForMessage(diagnostic.message.slice(prefix.length));
  }
}

export function dependencyRepairFromCheck(report: {
  ok?: boolean;
  error?: string;
  message?: unknown;
} | null): DependencyRepair | undefined {
  if (report?.ok === false && report.error === "workspace_refused") {
    return repairForMessage(report.message);
  }
}
