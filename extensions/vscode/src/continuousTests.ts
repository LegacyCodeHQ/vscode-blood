import { reachingTestNames } from "./reachingTests";

interface Selection {
  evaluated?: string;
  names?: string[];
}

export async function changedTestFiles(
  paths: Iterable<string>,
  previous: Map<string, string>,
  readStamp: (path: string) => Promise<string | undefined | null>,
  remember = true,
): Promise<Set<string>> {
  const changed = new Set<string>();
  await Promise.all([...paths].map(async path => {
    const stamp = await readStamp(path);
    if (stamp === previous.get(path)) return;
    changed.add(path);
    if (remember) {
      if (stamp) previous.set(path, stamp);
      else previous.delete(path);
    }
  }));
  return changed;
}

export async function continuousTestSelection(
  ask: (args: string[]) => Promise<string>,
  paths: readonly string[],
  previous?: string,
): Promise<Selection> {
  const targeted = previous !== undefined && paths.length > 0 &&
    paths.every(path => !/(^|\/)(package|workspace)\.blood$/.test(path));
  const targets = targeted ? ["--all-reaching", ...paths.map(path => "./" + path)] : [];
  try {
    const report = JSON.parse(await ask(["test", "--list", "--json", ...targets]));
    const names = reachingTestNames(report);
    const noMatches = names.length === 0 && report.refusals?.some(
      (refusal: { why: string }) => refusal.why === "no matching tests");
    const evaluated = report.evaluated;
    if ((report.ok !== true && !noMatches) || typeof evaluated !== "string" || !evaluated ||
      report.scope !== (targeted ? "Reaching" : "Workspace")) {
      return {};
    }
    if (!targeted) return { evaluated };
    if (evaluated === previous) return { evaluated, names: [] };
    // Keep skipped tests in the selection so Test Explorer can update their state.
    const skipped: string[] = report.exclusions?.map((entry: { name: string }) => entry.name) ?? [];
    const affected = [...names, ...skipped];
    if (affected.some(name => typeof name !== "string" || !name)) return {};
    return { evaluated, names: [...new Set(affected)] };
  } catch {
    // An invalid or incomplete listing cannot narrow the selected tests.
    return {};
  }
}

export function continuousTests(
  run: (paths: ReadonlySet<string>, queued: () => ReadonlySet<string>) => Promise<void>,
  delay: number,
) {
  let pending = new Set<string>();
  let active: Promise<void> | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let stopped = false;

  function flush(): void {
    if (active || stopped) return;
    const paths = pending;
    pending = new Set();
    active = run(paths, () => pending).finally(() => {
      active = undefined;
      if (pending.size && timer === undefined) schedule();
    });
  }

  function schedule(): void {
    if (timer !== undefined) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = undefined;
      flush();
    }, delay);
  }

  return {
    start: flush,
    changed(path: string) {
      if (stopped) return;
      pending.add(path);
      schedule();
    },
    async stop() {
      stopped = true;
      pending.clear();
      if (timer !== undefined) clearTimeout(timer);
      await active;
    },
  };
}
